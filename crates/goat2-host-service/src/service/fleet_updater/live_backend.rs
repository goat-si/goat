//! The live fleet backend's own methods, script output and the OpenCodex update plan helpers.

use super::*;

impl LiveFleetBackend {
    /// Creates a new [`LiveFleetBackend`].
    #[must_use]
    pub fn new(
        local_host_label: impl Into<String>,
        local_version: impl Into<String>,
        release_base_url: Option<String>,
        remote_peers: RemotePeersFn,
    ) -> Self {
        // The config the system ssh reads (Windows: the profile's, never HOME's).
        let ssh_config_path = crate::config::ssh_home_dir()
            .ok()
            .map(|h| h.join(".ssh").join("config"));
        Self {
            local_host_label: local_host_label.into(),
            local_version: local_version.into(),
            release_base_url: release_base_url.filter(|s| !s.trim().is_empty()),
            npm_registry_base_url: DEFAULT_NPM_REGISTRY_BASE_URL.to_string(),
            opencodex_latest_url: DEFAULT_OPENCODEX_LATEST_URL.to_string(),
            agy_manifest_base_url: DEFAULT_AGY_MANIFEST_BASE_URL.to_string(),
            cursor_install_url: DEFAULT_CURSOR_INSTALL_URL.to_string(),
            remote_peers,
            ssh_config_path,
            host_owner: crate::config::HostOwner::App,
            desktop_app_path: None,
            data_dir: None,
            runtime_home: None,
            runtime_app_dirs: None,
            windows_runtimes: cfg!(windows),
            windows_path: None,
            checked_installs: Mutex::new(HashMap::new()),
            running_updates: Arc::new(Mutex::new(HashSet::new())),
            staged_server: Mutex::new(None),
            update_wait: Duration::from_secs(240),
            // The coordinator's 30-second host deadline must fire first so an unanswered
            // probe is reported as a timeout and remains retryable in the update dialog.
            command_timeout: Duration::from_secs(45),
            version_cache: Mutex::new(HashMap::new()),
        }
    }

    /// Overrides the `~/.ssh/config` path read during target discovery (pass `None` to disable).
    #[must_use]
    pub fn with_ssh_config_path(mut self, path: Option<PathBuf>) -> Self {
        self.ssh_config_path = path;
        self
    }

    /// Sets whether this host is owned by the desktop app or runs as a headless service.
    /// Headless `HostOwner::Service` hosts do not probe `desktop_app_path` on disk.
    #[must_use]
    pub fn with_host_owner(mut self, owner: crate::config::HostOwner) -> Self {
        self.host_owner = owner;
        self
    }

    /// Sets the desktop app bundle probed for this machine's desktop row
    /// ([`goat2_fleet::desktop_app::installed_path`]).
    #[must_use]
    pub fn with_desktop_app_path(mut self, path: Option<PathBuf>) -> Self {
        self.desktop_app_path = path;
        self
    }

    /// Sets this host's data dir, where its serving host records the login-shell PATH and the
    /// provider binaries runtime probes and updates use ([crate::service::runtime_install::write_record]).
    #[must_use]
    pub fn with_data_dir(mut self, data_dir: Option<PathBuf>) -> Self {
        self.data_dir = data_dir;
        self
    }

    /// Sets the HOME this machine's runtime probe and updates see (fixture layouts in tests).
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn with_runtime_home(mut self, home: PathBuf) -> Self {
        self.runtime_home = Some(home);
        self
    }

    /// Sets the folders the runtime probe searches for OpenCodex.app (fixture layouts in tests).
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn with_runtime_app_dirs(mut self, dirs: Vec<PathBuf>) -> Self {
        self.runtime_app_dirs = Some(dirs);
        self
    }

    /// Sets how long an update waits for its command (tests only).
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn with_update_wait(mut self, wait: Duration) -> Self {
        self.update_wait = wait;
        self
    }

    /// Runs this machine's runtime probe and updates the Windows way with `path` and `pathext`
    /// (fake binaries in tests, on any machine).
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn with_windows_runtimes(
        mut self,
        path: std::ffi::OsString,
        pathext: Option<std::ffi::OsString>,
    ) -> Self {
        self.windows_runtimes = true;
        self.windows_path = Some((path, pathext));
        self
    }

    /// Whether `target`'s runtimes are this machine's, found and updated the Windows way.
    pub(super) fn windows_local(&self, target: &FleetTarget) -> bool {
        target.is_local && self.windows_runtimes
    }

    /// Overrides the timeout used for individual local and SSH subprocess commands.
    #[must_use]
    pub fn with_command_timeout(mut self, timeout: Duration) -> Self {
        self.command_timeout = timeout;
        self
    }

    /// Overrides the npm registry base URL used to check latest provider CLI versions (useful for
    /// deterministic loopback tests).
    #[must_use]
    pub fn with_npm_registry_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.npm_registry_base_url = base_url.into();
        self
    }

    /// Overrides the OpenCodex release `latest.json` URL (deterministic loopback tests).
    #[must_use]
    pub fn with_opencodex_latest_url(mut self, url: impl Into<String>) -> Self {
        self.opencodex_latest_url = url.into();
        self
    }

    /// Overrides the Antigravity CLI manifest base URL (deterministic loopback tests).
    #[must_use]
    pub fn with_agy_manifest_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.agy_manifest_base_url = base_url.into();
        self
    }

    /// Overrides where Cursor's installer script (its latest release) is read (tests only).
    #[must_use]
    pub fn with_cursor_install_url(mut self, url: impl Into<String>) -> Self {
        self.cursor_install_url = url.into();
        self
    }

    pub(super) fn cached_version(&self, cache_key: &str) -> Option<Option<String>> {
        let guard = self.version_cache.lock().unwrap_or_else(|e| e.into_inner());
        let (ts, val) = guard.get(cache_key)?;
        if ts.elapsed() < VERSION_CACHE_TTL {
            Some(val.clone())
        } else {
            None
        }
    }

    pub(super) fn store_cached_version(&self, cache_key: String, value: Option<String>) {
        let mut guard = self.version_cache.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(cache_key, (std::time::Instant::now(), value));
    }

    /// Fetches the latest `goat2-host` server version from `release_base_url`: a host feed's tag,
    /// or `latest`, `manifest.json` or `latest.json` under a base, as `goat2 update` resolves it
    /// (crate::update::release_source).
    pub async fn fetch_latest_server_version(&self) -> Option<String> {
        let base_raw = self.release_base_url.as_deref()?;
        let cache_key = format!("server:{base_raw}");
        if let Some(hit) = self.cached_version(&cache_key) {
            return hit;
        }
        let source = crate::update::validate_release_base_url(base_raw).ok()?;
        let mut resolved = None;
        for (url, document) in crate::update::release_source::version_sources(&source) {
            let Some((200, body)) = fetch_bounded_text(&url, VERSION_FETCH_TIMEOUT).await else {
                continue;
            };
            if let Some(version) = crate::update::release_source::version_from(document, &body) {
                resolved = Some(version);
                break;
            }
        }

        self.store_cached_version(cache_key, resolved.clone());
        resolved
    }

    /// Resolves the latest published version of a provider CLI or OpenCodex runtime on a machine
    /// of `platform` (only Antigravity's feed is per platform), or says why it cannot
    /// ([`crate::service::fleet_latest`]).
    pub async fn fetch_latest_runtime_version(
        &self,
        runtime: &str,
        platform: Option<RuntimePlatform>,
    ) -> Result<String, LatestVersionMiss> {
        let (cache_key, url_str, parse): (String, String, VersionParser) =
            match latest_version_source(runtime) {
                LatestVersionSource::None => return Err(LatestVersionMiss::NoFeed),
                LatestVersionSource::Npm(pkg) => {
                    let base = self.npm_registry_base_url.trim_end_matches('/');
                    let encoded = pkg.replace('/', "%2f");
                    (
                        format!("runtime:{runtime}"),
                        format!("{base}/{encoded}/latest"),
                        |body| {
                            serde_json::from_slice::<serde_json::Value>(body)
                                .ok()
                                .and_then(|json| extract_json_version_field(&json))
                        },
                    )
                }
                LatestVersionSource::OpenCodexRelease => (
                    format!("runtime:{runtime}"),
                    self.opencodex_latest_url.clone(),
                    parse_opencodex_latest,
                ),
                LatestVersionSource::AgyManifest => {
                    let target =
                        agy_manifest_target(platform.ok_or(LatestVersionMiss::PlatformUnknown)?);
                    let base = self.agy_manifest_base_url.trim_end_matches('/');
                    (
                        format!("runtime:{runtime}:{target}"),
                        format!("{base}/{target}.json"),
                        parse_agy_manifest,
                    )
                }
                LatestVersionSource::CursorInstaller => (
                    format!("runtime:{runtime}"),
                    self.cursor_install_url.clone(),
                    parse_cursor_install_script,
                ),
            };
        if let Some(hit) = self.cached_version(&cache_key) {
            return hit.ok_or(LatestVersionMiss::FeedUnreachable);
        }
        let resolved = match url::Url::parse(&url_str) {
            Ok(url) => match fetch_bounded_text(&url, VERSION_FETCH_TIMEOUT).await {
                Some((200, body)) => parse(&body),
                _ => None,
            },
            Err(_) => None,
        };
        self.store_cached_version(cache_key, resolved.clone());
        resolved.ok_or(LatestVersionMiss::FeedUnreachable)
    }

    pub(super) async fn run_local_command<S: AsRef<std::ffi::OsStr>>(
        &self,
        program: &std::ffi::OsStr,
        args: &[S],
        timeout: Duration,
    ) -> Result<(bool, String, String), String> {
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let name = std::path::Path::new(program)
            .file_name()
            .unwrap_or(program)
            .to_string_lossy()
            .into_owned();
        let mut cmd = Command::new(program);
        cmd.no_console_window();
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let output = tokio::time::timeout(
            timeout,
            goat2_engine_api::spawn_guard::tokio_output(&mut cmd),
        )
        .await
        .map_err(|_| format!("command `{name}` timed out after {}s", timeout.as_secs()))?
        .map_err(|e| format!("failed to execute `{name}`: {e}"))?;
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        Ok((output.status.success(), stdout, stderr))
    }

    /// Stages GOAT 2 server release `version` from `base_url` for this machine with this host's own
    /// binary (`update --stage-only`: download, signature and checksum checks, unpack and publish,
    /// leaving launchers and the running server alone) and keeps it for
    /// [FleetBackend::start_staged_server_update].
    ///
    /// Running `update --yes` here instead would restart the service from a child of this host: the
    /// restart ends that child with the host (systemd's cgroup, launchd's process group, the Windows
    /// scheduled task's job) before it switches launchers, this host never answers the apply, and on
    /// Windows a bare `goat2-host` is often not on PATH at all.
    pub(super) async fn stage_own_server(
        &self,
        base_url: &str,
        version: &str,
        timeout: Duration,
    ) -> Result<(), String> {
        let exe = std::env::current_exe()
            .map_err(|e| format!("cannot find this host's own binary: {e}"))?;
        let mut args: Vec<std::ffi::OsString> = [
            "update",
            "--stage-only",
            "--base-url",
            base_url,
            "--version",
            version,
        ]
        .into_iter()
        .map(Into::into)
        .collect();
        if let Some(dir) = &self.data_dir {
            args.push("--data-dir".into());
            args.push(dir.clone().into_os_string());
        }
        let (ok, _stdout, stderr) = self
            .run_local_command(exe.as_os_str(), &args, timeout)
            .await?;
        if !ok {
            return Err(format!(
                "local server update failed: {}",
                failure_detail(&stderr)
            ));
        }
        *self.staged_server.lock().unwrap_or_else(|p| p.into_inner()) = Some(version.to_owned());
        Ok(())
    }

    /// Starts the detached updater for the release [Self::stage_own_server] staged: `update --yes
    /// --restart-unmanaged` from this host's own binary, the same replacement automatic updates use
    /// ([crate::service::auto_update::start_detached_server_update_from]: its own systemd unit or
    /// process group, or on Windows a process outside the scheduled task's job), so it outlives the
    /// restart it causes. It switches, stops or restarts nothing until `<data dir>/server-update.go`
    /// exists (`--go-file`); this host writes it [REPLY_HANDOFF] after this call returned, which is
    /// the apply's last step, so the apply's answer has been handed to its writer and that writer's own
    /// bound has passed. Until the updater's end is confirmed this machine starts no other server
    /// updater and no other update (the claim automatic updates share,
    /// [crate::service::auto_update::server_updater_running]); an end that cannot be confirmed keeps
    /// it so until this host restarts. Its output goes to `<data dir>/server-update.log`.
    pub(super) async fn start_own_server_update(
        &self,
        interrupt_running: bool,
    ) -> Result<(), String> {
        let Some(version) = self
            .staged_server
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
        else {
            return Ok(());
        };
        let data_dir = self
            .data_dir
            .clone()
            .ok_or("this host's data directory is unknown")?;
        let exe = std::env::current_exe()
            .map_err(|e| format!("cannot find this host's own binary: {e}"))?;
        let base_url = self.release_base_url.clone();
        let deadline = crate::service::auto_update::UPDATER_DEADLINE;
        let not_after_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
            .saturating_add(u64::try_from(deadline.as_millis()).unwrap_or(u64::MAX));
        let go = data_dir.join("server-update.go");
        // A go left by an earlier start must not release this one.
        match std::fs::remove_file(&go) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("cannot clear {}: {e}", go.display())),
        }
        let go_arg = go.clone();
        // It may wait for systemd-run to confirm its unit (up to 15 s): off the async workers.
        tokio::task::spawn_blocking(move || {
            crate::service::auto_update::start_detached_server_update_from(
                &exe,
                &data_dir,
                &version,
                base_url.as_deref(),
                &data_dir.join("server-update.log"),
                not_after_ms,
                Some(&go_arg),
                interrupt_running,
            )
        })
        .await
        .map_err(|e| format!("the server updater could not start: {e}"))??;
        // The claim the updater holds is released by its own watcher; nothing here waits for its end.
        tokio::spawn(async move {
            tokio::time::sleep(REPLY_HANDOFF).await;
            if let Err(e) = std::fs::write(&go, b"go\n") {
                // The updater goes on by itself after its own bound (update::GO_FILE_MAX_WAIT).
                tracing::warn!(error = %e, "could not release the server updater");
            }
        });
        Ok(())
    }

    /// Refuses an update while this machine's own server updater may still restart it.
    pub(super) fn refuse_while_restarting(&self) -> Result<(), String> {
        if crate::service::auto_update::server_updater_running() {
            return Err(
                "a GOAT 2 server update is still running on this machine and will restart it; check again once it is back"
                    .to_owned(),
            );
        }
        Ok(())
    }

    pub(super) async fn run_ssh_command(
        &self,
        host: &str,
        remote_cmd: &str,
        timeout: Duration,
    ) -> Result<(bool, String, String), String> {
        if !is_valid_ssh_host_alias(host) {
            return Err(format!("invalid SSH host alias: {host}"));
        }
        crate::ssh::pin::secure_all_in(None)?;
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let mut cmd = Command::new("ssh");
        cmd.no_console_window();
        cmd.args([
            "-o",
            "BatchMode=yes",
            "-o",
            "PasswordAuthentication=no",
            "-o",
            "KbdInteractiveAuthentication=no",
            "-o",
            "ConnectTimeout=45",
            "--",
            host,
            remote_cmd,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
        let output = tokio::time::timeout(
            timeout,
            goat2_engine_api::spawn_guard::tokio_output(&mut cmd),
        )
        .await
        .map_err(|_| {
            format!(
                "SSH command to `{host}` timed out after {}s",
                timeout.as_secs()
            )
        })?
        .map_err(|e| format!("failed to invoke ssh for `{host}`: {e}"))?;
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        Ok((output.status.success(), stdout, stderr))
    }

    /// The command running `script` with `sh -c` on this machine (HOME as configured) or over SSH
    /// through the remote login shell.
    pub(super) fn runtime_command(
        &self,
        target: &FleetTarget,
        script: &str,
    ) -> Result<Command, String> {
        let mut cmd = if target.is_local {
            if self.windows_runtimes {
                return Err(WINDOWS_SH.to_owned());
            }
            use goat2_engine_api::spawn_guard::NoConsoleWindow;
            let mut cmd = Command::new("sh");
            cmd.no_console_window();
            cmd.args(["-c", script]);
            if let Some(home) = &self.runtime_home {
                cmd.env("HOME", home);
            }
            cmd
        } else {
            if target.platform.starts_with("windows") {
                return Err(REMOTE_WINDOWS.to_owned());
            }
            if !is_valid_ssh_host_alias(&target.host) {
                return Err(format!("invalid SSH host alias: {}", target.host));
            }
            crate::ssh::pin::secure_all_in(None)?;
            // The remote login shell runs `sh -c '<script>'`, whatever shell it is.
            let remote = format!("sh -c {}", runtime_install::sh_quote(script));
            use goat2_engine_api::spawn_guard::NoConsoleWindow;
            let mut cmd = Command::new("ssh");
            cmd.no_console_window();
            cmd.args([
                "-o",
                "BatchMode=yes",
                "-o",
                "PasswordAuthentication=no",
                "-o",
                "KbdInteractiveAuthentication=no",
                "-o",
                "ConnectTimeout=45",
                "--",
                &target.host,
                &remote,
            ]);
            cmd
        };
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        Ok(cmd)
    }

    /// Runs a read-only runtime script (probe, version, role), stopped at `timeout`.
    pub(super) async fn run_runtime_script(
        &self,
        target: &FleetTarget,
        script: &str,
        timeout: Duration,
    ) -> Result<ScriptOutput, String> {
        let mut cmd = self.runtime_command(target, script)?;
        cmd.kill_on_drop(true);
        // Spawned under the spawn lock (macOS close-on-exec race, docs/lanes/goat2_spawn_cloexec.md).
        let output = tokio::time::timeout(
            timeout,
            goat2_engine_api::spawn_guard::tokio_output(&mut cmd),
        )
        .await
        .map_err(|_| format!("the command timed out after {}s", timeout.as_secs()))?
        .map_err(|e| format!("could not start the command: {e}"))?;
        Ok(ScriptOutput::from(output))
    }

    /// Runs an update script and never stops it: killing an installer midway leaves the runtime
    /// half replaced (GOAT 1 providerMaintenanceRunner.ts:193-195 runs installers without a
    /// timeout). After `wait` GOAT stops waiting and says so; the install stays marked as
    /// updating, and no other update of it starts, until the command ends.
    pub(super) async fn run_update_script(
        &self,
        target: &FleetTarget,
        row: &str,
        script: &str,
        wait: Duration,
    ) -> Result<ScriptOutput, String> {
        let command = self.runtime_command(target, script);
        self.run_update_child(target, row, command, wait).await
    }

    /// [Self::run_update_script] for a command already built (a Windows native update).
    pub(super) async fn run_update_child(
        &self,
        target: &FleetTarget,
        row: &str,
        command: Result<Command, String>,
        wait: Duration,
    ) -> Result<ScriptOutput, String> {
        let key = (target.id.clone(), row.to_owned());
        {
            let mut running = self
                .running_updates
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if !running.insert(key.clone()) {
                return Err(format!(
                    "an update of {row} on {} is still running; check again when it ends",
                    where_label(target)
                ));
            }
        }
        let release = {
            let running = Arc::clone(&self.running_updates);
            let key = key.clone();
            move || {
                running
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(&key);
            }
        };
        let child = match command.and_then(|mut cmd| {
            cmd.kill_on_drop(false);
            goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
                .map_err(|e| format!("could not start the command: {e}"))
        }) {
            Ok(child) => child,
            Err(err) => {
                release();
                return Err(err);
            }
        };
        let (done, result) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let output = child.wait_with_output().await;
            release();
            let _ = done.send(output);
        });
        match tokio::time::timeout(wait, result).await {
            Ok(Ok(Ok(output))) => Ok(ScriptOutput::from(output)),
            Ok(Ok(Err(err))) => Err(format!("could not wait for the command: {err}")),
            Ok(Err(_)) => Err("the command's waiter ended without a result".to_owned()),
            Err(_) => Err(format!(
                "is still running after {}s; GOAT leaves it to finish (stopping an installer midway can break the install) and will not start another update of {row} there until it ends. Check again in a few minutes",
                wait.as_secs()
            )),
        }
    }

    /// OpenCodex's read-only plan for updating `install` to `version` (`ocx update --plan --json`):
    /// the token to bind the update to, or why it must not start.
    pub(super) async fn opencodex_plan(
        &self,
        target: &FleetTarget,
        install: &RuntimeInstall,
        login_path: &str,
        version: &str,
    ) -> Result<OcxPlan, String> {
        let script = runtime_install::plan_command(install, login_path, version);
        // The plan resolves the version with a registry query (OpenCodex: 12 s timeout).
        let out = self
            .run_runtime_script(target, &script, Duration::from_secs(60))
            .await
            .map_err(|e| format!("OpenCodex's update plan on {}: {e}", where_label(target)))?;
        if out.code != Some(0) {
            return Err(format!(
                "OpenCodex's update plan on {} {}",
                where_label(target),
                out.failure()
            ));
        }
        read_ocx_plan(&out.stdout).map_err(|why| {
            format!(
                "OpenCodex will not update on {} now: {why}",
                where_label(target)
            )
        })
    }

    /// What the probe script found on `target`, and the login PATH updates there run under
    /// (None for a remote machine whose GOAT never recorded one).
    pub(super) async fn runtime_facts(
        &self,
        target: &FleetTarget,
    ) -> Result<(ProbeFacts, Option<String>), String> {
        if self.windows_local(target) {
            return Ok(self.windows_runtime_facts().await);
        }
        let record = self
            .data_dir
            .as_ref()
            .filter(|_| target.is_local)
            .map(|dir| dir.join(runtime_install::RECORD_FILE));
        let script = runtime_install::probe_script(
            record.as_deref(),
            target.is_local,
            self.runtime_app_dirs.as_deref(),
        );
        let out = self
            .run_runtime_script(target, &script, self.command_timeout)
            .await?;
        if out.code != Some(0) {
            return Err(format!(
                "the runtime probe on {} {}",
                where_label(target),
                out.failure()
            ));
        }
        let facts = runtime_install::parse_probe(&out.stdout);
        let login_path = match &facts.record {
            Some(record) => Some(record.login_path.clone()),
            // This host's own PATH is its login-shell PATH (goat2-host hydrates it at start).
            None if target.is_local => std::env::var("PATH").ok().filter(|p| !p.is_empty()),
            None => None,
        };
        Ok((facts, login_path))
    }

    /// The OpenCodex Home/Child role, read from the machine's OpenCodex command.
    pub(super) async fn opencodex_role(
        &self,
        target: &FleetTarget,
        install: &RuntimeInstall,
        login_path: Option<&str>,
    ) -> RoleRead {
        if self.windows_local(target) {
            return self.opencodex_role_windows(install, login_path).await;
        }
        self.opencodex_role_sh(target, install, login_path).await
    }

    /// [Self::opencodex_role] on Windows: the Desktop install's own `ocx.exe`, started natively.
    async fn opencodex_role_windows(
        &self,
        install: &RuntimeInstall,
        login_path: Option<&str>,
    ) -> RoleRead {
        let mut last = RoleRead::Unknown("no OpenCodex command to ask".into());
        for args in [&["link", "status", "--json"][..], &["status", "--json"][..]] {
            let mut cmd = crate::service::runtime_install_windows::native_command(
                std::path::Path::new(&install.command),
            );
            cmd.args(args).kill_on_drop(true);
            if let Some(path) = login_path {
                cmd.env("PATH", path);
            }
            let output = tokio::time::timeout(
                self.command_timeout,
                goat2_engine_api::spawn_guard::tokio_output(&mut cmd),
            )
            .await;
            last = match output {
                Ok(Ok(out)) => {
                    let out = ScriptOutput::from(out);
                    read_opencodex_role(out.code == Some(0), &out.stdout)
                }
                Ok(Err(e)) => RoleRead::Unknown(format!("could not start ocx: {e}")),
                Err(_) => RoleRead::Unknown("ocx did not answer in time".into()),
            };
            if last.role().is_some() || matches!(last, RoleRead::Standalone) {
                break;
            }
        }
        last
    }

    /// This Windows machine's runtimes, found in-process (runtime_install_windows), and the PATH
    /// updates run under: the serving host's recorded PATH, else this process's own.
    pub(super) async fn windows_runtime_facts(&self) -> (ProbeFacts, Option<String>) {
        let record = self
            .data_dir
            .as_ref()
            .and_then(|dir| std::fs::read_to_string(dir.join(runtime_install::RECORD_FILE)).ok())
            .and_then(|text| runtime_install::parse_record(&text));
        let (path, pathext) = match &self.windows_path {
            Some((path, pathext)) => (path.clone(), pathext.clone()),
            None => (
                record
                    .as_ref()
                    .map(|r| std::ffi::OsString::from(&r.login_path))
                    .or_else(|| std::env::var_os("PATH"))
                    .unwrap_or_default(),
                std::env::var_os("PATHEXT"),
            ),
        };
        let facts =
            crate::service::runtime_install_windows::probe(&path, pathext.as_deref(), record).await;
        let login_path = (!path.is_empty()).then(|| path.to_string_lossy().into_owned());
        (facts, login_path)
    }

    pub(super) async fn opencodex_role_sh(
        &self,
        target: &FleetTarget,
        install: &RuntimeInstall,
        login_path: Option<&str>,
    ) -> RoleRead {
        let command = runtime_install::sh_quote(&install.command);
        let path = login_path
            .map(|p| format!("PATH={}; export PATH\n", runtime_install::sh_quote(p)))
            .unwrap_or_default();
        let script = format!(
            "{path}{command} link status --json </dev/null 2>/dev/null || {command} status --json </dev/null 2>/dev/null\n"
        );
        match self
            .run_runtime_script(target, &script, self.command_timeout)
            .await
        {
            Ok(out) => read_opencodex_role(out.code == Some(0), &out.stdout),
            Err(err) => RoleRead::Unknown(err),
        }
    }
}

impl From<std::process::Output> for ScriptOutput {
    fn from(output: std::process::Output) -> Self {
        Self {
            code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }
}

impl ScriptOutput {
    /// "exited with code N: <what it printed>", redacted and bounded: stderr, else stdout (a tool
    /// such as `ocx update --json` reports its refusal there), else that it printed nothing.
    pub(super) fn failure(&self) -> String {
        let status = match self.code {
            Some(code) => format!("exited with code {code}"),
            None => "was stopped by a signal".to_owned(),
        };
        let detail = [&self.stderr, &self.stdout]
            .into_iter()
            .map(|text| failure_detail(text))
            .find(|text| !text.is_empty());
        match detail {
            Some(detail) => format!("{status}: {detail}"),
            None => format!("{status} and printed nothing"),
        }
    }
}

/// How long after an apply started this machine's own server updater (its last step) the updater is
/// let go (`update --go-file`): the apply's answer is handed to its writer as the apply returns, and
/// the writers bound a stalled write (a `/mesh/rpc` answer gets 10 s), so the restart never begins
/// while that answer may still be going out.
pub(super) const REPLY_HANDOFF: Duration = Duration::from_secs(15);

/// A step only a POSIX shell runs (OpenCodex's role, sync and plan) asked of this Windows machine.
pub(super) const WINDOWS_SH: &str =
    "This step runs through sh, which Windows does not have; run it on that machine.";
/// A Windows machine reached over SSH: its runtimes are checked by its own GOAT (this check runs
/// POSIX shell commands there).
pub(super) const REMOTE_WINDOWS: &str = "GOAT checks a Windows machine's runtimes on that machine (its own GOAT does it); over SSH there is no sh to run the check.";

/// What OpenCodex's plan allows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum OcxPlan {
    /// Start the update, bound to this plan token.
    Apply(String),
    /// Already on the version.
    UpToDate,
}

/// Reads `ocx update --plan --json` (`ocx.update.plan/1`): an update OpenCodex reports in flight, a
/// refusal or a missing or malformed token stops it; Err is the reason, redacted and bounded.
pub(super) fn read_ocx_plan(stdout: &str) -> Result<OcxPlan, String> {
    let plan: serde_json::Value = serde_json::from_str(stdout.trim())
        .map_err(|_| "its update plan was not JSON".to_owned())?;
    let text = |key: &str| {
        plan.get(key)
            .and_then(serde_json::Value::as_str)
            .map(|s| crate::ssh::host_prepare::command_output_text(s, None, 64))
    };
    if plan
        .get("updateInFlight")
        .and_then(serde_json::Value::as_bool)
        != Some(false)
    {
        return Err(
            "an OpenCodex update is in flight there (or OpenCodex cannot tell), so GOAT does not start another; check again later"
                .to_owned(),
        );
    }
    if text("reason").as_deref() == Some("up-to-date") {
        return Ok(OcxPlan::UpToDate);
    }
    if plan.get("canApply").and_then(serde_json::Value::as_bool) != Some(true) {
        return Err(format!(
            "OpenCodex refused the plan ({})",
            text("reason").unwrap_or_else(|| "no reason given".to_owned())
        ));
    }
    match plan.get("planToken").and_then(serde_json::Value::as_str) {
        Some(token) if runtime_install::is_plan_token(token) => {
            Ok(OcxPlan::Apply(token.to_owned()))
        }
        _ => Err("its update plan had no usable token".to_owned()),
    }
}

/// The one `ocx.update.result/1` object an OpenCodex pinned update prints on stdout.
pub(super) fn ocx_result(stdout: &str) -> Option<serde_json::Value> {
    stdout
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line.trim()).ok())
        .find(|v| {
            v.get("schema").and_then(serde_json::Value::as_str) == Some("ocx.update.result/1")
        })
}

/// A string field of that object, redacted and bounded.
pub(super) fn ocx_result_field(result: &Option<serde_json::Value>, key: &str) -> Option<String> {
    result
        .as_ref()
        .and_then(|v| v.get(key))
        .and_then(serde_json::Value::as_str)
        .map(|s| crate::ssh::host_prepare::command_output_text(s, None, 64))
}

/// What a failed OpenCodex pinned update means, from its exit code and its one `ocx.update.result/1`
/// JSON object (OpenCodex `update.orchestrated/1`): 10 refused before any change, 11 failed with
/// the previous version verified active, 12 unverified or still running, 64 invalid usage.
pub(super) fn ocx_update_failure(out: &ScriptOutput) -> String {
    let result = ocx_result(&out.stdout);
    let field = |key: &str| ocx_result_field(&result, key);
    let code = field("error").unwrap_or_else(|| "no error code".to_owned());
    let rolled_back = result
        .as_ref()
        .and_then(|v| v.get("rolledBack"))
        .and_then(serde_json::Value::as_bool)
        == Some(true);
    let said = failure_detail(&out.stderr);
    let said = if said.is_empty() {
        String::new()
    } else {
        format!(" ({said})")
    };
    let meaning = match out.code {
        Some(10) => format!("OpenCodex refused the update before changing anything: {code}"),
        Some(11) => format!(
            "the update failed ({code}); OpenCodex verified {} is active again{}",
            field("fromVersion").unwrap_or_else(|| "the previous version".to_owned()),
            if rolled_back {
                " (its installer rolled back)"
            } else {
                ""
            }
        ),
        Some(12) => format!(
            "OpenCodex could not verify the update ({code}); it may still be finishing. GOAT does not retry it; check again later"
        ),
        Some(64) => "OpenCodex rejected the update command as invalid usage".to_owned(),
        _ => return out.failure(),
    };
    format!(
        "exited with code {}: {meaning}{said}",
        out.code.unwrap_or_default()
    )
}
pub(super) const NO_LOGIN_PATH: &str = "GOAT on this machine has not recorded its login-shell PATH yet (it records it when it starts), so runtimes there cannot be updated from here; update GOAT on that machine, then check again.";

pub(super) fn where_label(target: &FleetTarget) -> String {
    if target.is_local {
        "this machine".to_owned()
    } else {
        format!("`{}`", target.host)
    }
}

/// The row a probed install becomes: offered only when its kind has an update channel, the
/// machine's login PATH is known, its version was read and a newer one is published.
pub(super) fn install_snapshot(
    install: &RuntimeInstall,
    current: Option<String>,
    latest: Result<String, LatestVersionMiss>,
    login_path_known: bool,
    role: &RoleRead,
) -> RuntimeProbeSnapshot {
    let available = latest.as_ref().ok().cloned();
    let update_avail = runtime_update_available(current.as_deref(), available.as_deref());
    // A machine whose OpenCodex role is unknown may be a Child: no update outside Home-first order.
    let unknown_role = match role {
        RoleRead::Unknown(why) if install.row == OPENCODEX_RUNTIME => {
            Some(unknown_role_reason(why))
        }
        _ => None,
    };
    let refusal = install.refusal().or(unknown_role);
    let (selectable, reason) = if current.is_some() && available.is_some() && !update_avail {
        (false, Some("up_to_date".to_owned()))
    } else if let Some(why) = refusal {
        (false, Some(why))
    } else if !login_path_known {
        (false, Some(NO_LOGIN_PATH.to_owned()))
    } else if current.is_none() {
        (
            false,
            Some(format!(
                "GOAT could not read the version of {}, so it will not update it.",
                install.command
            )),
        )
    } else if let Err(miss) = latest {
        (false, Some(miss.reason().to_owned()))
    } else {
        (true, None)
    };
    let is_ocx = install.runtime == OPENCODEX_RUNTIME;
    RuntimeProbeSnapshot {
        runtime: install.row.clone(),
        kind: if is_ocx {
            FleetRuntimeKind::Opencodex
        } else {
            FleetRuntimeKind::ProviderCli
        },
        open_codex_role: if install.row == OPENCODEX_RUNTIME {
            role.role()
        } else {
            None
        },
        current_version: current,
        available_version: available,
        selectable,
        reason,
        migrate_from: match &install.kind {
            runtime_install::InstallKind::NpmMigrate { from, .. } => Some((*from).to_owned()),
            _ => None,
        },
    }
}

pub(super) fn unknown_role_reason(why: &str) -> String {
    format!(
        "GOAT could not read this machine's OpenCodex role, Home or Child ({why}), so it does not update it outside the Home-first order; check again."
    )
}

/// Whether the install's command is an `ocx` to run (an app bundle row is not).
pub(super) fn runs_ocx(install: &RuntimeInstall) -> bool {
    let base = install
        .command
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    base == "ocx" || base == "ocx.exe"
}

pub(super) fn same_version(a: &str, b: &str) -> bool {
    a.trim().trim_start_matches('v') == b.trim().trim_start_matches('v')
}

impl LiveFleetBackend {
    /// Asks an OpenCodex Desktop install's own ocx whether it updates headlessly here
    /// (`ocx update --desktop --check --json`, OpenCodex 2.100.4+). None for any other install, and
    /// when that ocx has no headless Desktop updater on this OS (it answers usage, exit 64): the
    /// install then stays the app's ([runtime_install::DESKTOP_MANAGED]). Some((exit code, result))
    /// for exit 0 (up to date or an update available) and 2 (installed, old runtime still serving).
    pub(super) async fn desktop_headless_check(
        &self,
        target: &FleetTarget,
        install: &RuntimeInstall,
        login_path: Option<&str>,
    ) -> Option<(i32, runtime_install::DesktopHeadless)> {
        if install.kind != runtime_install::InstallKind::OpenCodexDesktop {
            return None;
        }
        let login_path = login_path?;
        let out = if self.windows_local(target) {
            if !install.command.to_ascii_lowercase().ends_with("ocx.exe") {
                return None;
            }
            let native = crate::service::runtime_install_windows::desktop_headless(
                install, login_path, true,
            );
            let mut cmd = native.command();
            cmd.kill_on_drop(true);
            let output = tokio::time::timeout(
                self.command_timeout,
                goat2_engine_api::spawn_guard::tokio_output(&mut cmd),
            )
            .await
            .ok()?
            .ok()?;
            ScriptOutput::from(output)
        } else {
            if !runs_ocx(install) {
                return None;
            }
            let script = runtime_install::desktop_headless_command(install, login_path, true);
            self.run_runtime_script(target, &script, self.command_timeout)
                .await
                .ok()?
        };
        let code = out.code.filter(|code| matches!(code, 0 | 2))?;
        runtime_install::parse_desktop_headless(&out.stdout).map(|result| (code, result))
    }

    /// Runs Claude Code's native update once more without the proxy its settings name (#4748):
    /// POSIX through [runtime_install::claude_direct_retry], Windows natively with a temporary
    /// `CLAUDE_CONFIG_DIR` removed when the update ended. None for any other install.
    pub(super) async fn claude_direct_retry(
        &self,
        target: &FleetTarget,
        install: &RuntimeInstall,
        login_path: &str,
        windows: bool,
    ) -> Option<Result<ScriptOutput, String>> {
        if !windows {
            let retry = runtime_install::claude_direct_retry(install, login_path)?;
            return Some(
                self.run_update_script(target, &install.row, &retry.script, self.update_wait)
                    .await,
            );
        }
        if install.runtime != "claude"
            || !matches!(
                install.kind,
                runtime_install::InstallKind::SelfUpdating { .. }
            )
        {
            return None;
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let config =
            std::env::temp_dir().join(format!("goat-claude-update.{}.{nanos}", std::process::id()));
        if let Err(e) = std::fs::create_dir(&config) {
            return Some(Err(format!("could not make a temporary folder: {e}")));
        }
        let native = crate::service::runtime_install_windows::claude_direct_retry(
            install, login_path, &config,
        )?;
        let result = self
            .run_update_child(target, &install.row, Ok(native.command()), self.update_wait)
            .await;
        // Still running after the wait: the folder stays (in the system temp) for the update using it.
        if result.is_ok() {
            let _ = std::fs::remove_dir_all(&config);
        }
        Some(result)
    }
}

/// Turns an OpenCodex Desktop row into what its own ocx answered: headless when the check reported
/// an install it can update (Some(latest version) to offer), refused with ocx's own words when an
/// install already happened but the old runtime still serves (exit 2). None leaves the row as it was.
pub(super) fn promote_desktop(
    install: &mut RuntimeInstall,
    check: Option<&(i32, runtime_install::DesktopHeadless)>,
) -> Option<String> {
    let (code, result) = check?;
    if *code == 2 || result.outcome == "old-runtime-serving" {
        install.kind = runtime_install::InstallKind::Refused(
            crate::ssh::host_prepare::command_output_text(&result.message, None, 400),
        );
        return None;
    }
    install.kind = runtime_install::InstallKind::OpenCodexDesktopHeadless;
    result.target_version.clone().or_else(|| {
        (!result.installed_version.is_empty()).then(|| result.installed_version.clone())
    })
}

/// Whether a finished `ocx update --desktop --json` updated the install: exit 0 with outcome
/// `updated`, `runtime-replaced` or `up-to-date`. Err is OpenCodex's own message (redacted and
/// bounded) with the meaning of its exit code.
pub(super) fn check_desktop_headless_result(out: &ScriptOutput) -> Result<(), String> {
    let result = runtime_install::parse_desktop_headless(&out.stdout);
    let done = matches!(
        result.as_ref().map(|r| r.outcome.as_str()),
        Some("updated" | "runtime-replaced" | "up-to-date")
    );
    if out.code == Some(0) && done {
        return Ok(());
    }
    let meaning = match out.code {
        Some(1) => "nothing was installed",
        Some(2) => "the new version is installed but the old runtime still serves",
        Some(3) => "OpenCodex could not confirm the outcome; check again later",
        Some(64) => "this OpenCodex has no headless Desktop updater here",
        _ => "OpenCodex did not report a finished update",
    };
    let said = result
        .map(|r| crate::ssh::host_prepare::command_output_text(&r.message, None, 400))
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| out.failure());
    Err(format!(
        "exited with code {}: {meaning} ({said})",
        out.code
            .map_or_else(|| "none".to_owned(), |c| c.to_string())
    ))
}
