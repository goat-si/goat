//! The live fleet backend's own methods, script output and the OpenCodex update plan helpers.

use super::*;

/// `ssh` or `sh`, never one that somebody put on `PATH` while the Vault fence is on.
fn system_program(name: &str) -> Result<PathBuf, String> {
    goat2_engine_api::vault_fence::program::system(name).map_err(|error| error.to_string())
}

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
            installs_closed: Default::default(),
            staged_server: Mutex::new(None),
            update_wait: Duration::from_secs(240),
            // The coordinator's 30-second host deadline must fire first so an unanswered
            // probe is reported as a timeout and remains retryable in the update dialog.
            command_timeout: Duration::from_secs(45),
            version_cache: Mutex::new(HashMap::new()),
            updater_fence: true,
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

    /// Stops consulting this process's server updater fence (tests only): parallel tests that claim
    /// it would otherwise refuse an unrelated fixture's updates.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn without_updater_fence(mut self) -> Self {
        self.updater_fence = false;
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
        guard.retain(|_, (ts, _)| ts.elapsed() < VERSION_CACHE_TTL);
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
                    // The registry this machine's npm uses (#4769), part of the cache key.
                    let base = self.npm_registry_base(pkg);
                    let encoded = pkg.replace('/', "%2f");
                    (
                        format!("runtime:{runtime}:{base}"),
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
            goat2_engine_api::spawn_guard::tokio_output_in_tree(&mut cmd),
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
        // The release --stage-only kept beside its signed checksums is verified again offline; it is
        // not downloaded a second time (#4768). Without it, the release source is read again.
        let kept = crate::update::default_prefix()
            .ok()
            .and_then(|prefix| crate::update::activation::kept_release(&prefix, &version));
        tokio::task::spawn_blocking(move || {
            use crate::service::auto_update::UpdateSource;
            let source = match (&kept, &base_url) {
                (Some(archive), _) => Some(UpdateSource::Archive(archive)),
                (None, Some(base)) => Some(UpdateSource::BaseUrl(base)),
                (None, None) => None,
            };
            crate::service::auto_update::start_detached_server_update_with(
                &exe,
                &data_dir,
                &version,
                source,
                &data_dir.join("server-update.log"),
                not_after_ms,
                Some(crate::service::auto_update::DialogRelease {
                    go_file: Some(&go_arg),
                    interrupt_running,
                }),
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
        if self.updater_fence && crate::service::auto_update::server_updater_running() {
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
        let mut cmd = Command::new(system_program("ssh")?);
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
            goat2_host_kit::fenced_start::output_behind_fence(&mut cmd),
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
            let mut cmd = Command::new(system_program("sh")?);
            cmd.no_console_window();
            // A runtime probe or script never inherits the host's identity, ports or tokens.
            goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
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
            let mut cmd = Command::new(system_program("ssh")?);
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

    /// Runs a read-only runtime script (probe, version, role), stopped at `timeout`. On this machine it starts whatever has the
    /// name of a runtime, which agents can have put there, so with a Vault fence it runs behind it.
    pub(super) async fn run_runtime_script(
        &self,
        target: &FleetTarget,
        script: &str,
        timeout: Duration,
    ) -> Result<ScriptOutput, String> {
        let mut cmd = self.runtime_command(target, script)?;
        cmd.kill_on_drop(true);
        // For another machine this is ssh, which runs what files of the person name ([crate::ssh::host_key]).
        let output = goat2_host_kit::fenced_start::output_behind_fence(&mut cmd);
        let output = tokio::time::timeout(timeout, output)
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
        hold: Option<Box<dyn std::any::Any + Send>>,
    ) -> Result<ScriptOutput, String> {
        let command = self.unfenced_command(target, script).await;
        self.run_update_child(target, row, command, wait, hold)
            .await
    }

    /// [Self::run_update_script] for a command already built (a Windows native update). `hold` (the
    /// machine's npm lock, what keeps agents from starting) is kept until the command ends, also after GOAT stops waiting (#4769).
    pub(super) async fn run_update_child(
        &self,
        target: &FleetTarget,
        row: &str,
        command: Result<Command, String>,
        wait: Duration,
        hold: Option<Box<dyn std::any::Any + Send>>,
    ) -> Result<ScriptOutput, String> {
        let key = (target.id.clone(), row.to_owned());
        {
            let mut running = self
                .running_updates
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if self
                .installs_closed
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                return Err("GOAT is stopping for its own update".to_owned());
            }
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
        let started = async {
            let mut cmd = command?;
            cmd.kill_on_drop(false);
            let started = if target.is_local {
                goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
            } else {
                goat2_host_kit::fenced_start::spawn_behind_fence(&mut cmd).await
            };
            started.map_err(|e| format!("could not start the command: {e}"))
        };
        let child = match started.await {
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
            drop(hold);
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
        let out = if self.windows_local(target) {
            let native =
                crate::service::runtime_install_windows::plan_command(install, login_path, version);
            let mut cmd = native.command();
            cmd.kill_on_drop(true);
            let output = tokio::time::timeout(
                Duration::from_secs(60),
                goat2_engine_api::spawn_guard::tokio_output_in_tree(&mut cmd),
            )
            .await
            .map_err(|_| {
                format!(
                    "OpenCodex's update plan on {}: the command timed out after 60s",
                    where_label(target)
                )
            })?
            .map_err(|e| {
                format!(
                    "OpenCodex's update plan on {}: could not start the command: {e}",
                    where_label(target)
                )
            })?;
            ScriptOutput::from(output)
        } else {
            let script = runtime_install::plan_command(install, login_path, version);
            // The plan resolves the version with a registry query (OpenCodex: 12 s timeout).
            self.run_runtime_script(target, &script, Duration::from_secs(60))
                .await
                .map_err(|e| format!("OpenCodex's update plan on {}: {e}", where_label(target)))?
        };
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
        let app_dirs = self.runtime_app_dirs.as_deref();
        // Behind the Vault fence nobody can read the record.
        let is_fenced = target.is_local && goat2_engine_api::vault_fence::active().is_some();
        let own_record = (record.as_deref())
            .filter(|_| is_fenced)
            .map(|file| std::fs::read_to_string(file).unwrap_or_default());
        let script = match &own_record {
            Some(text) => runtime_install::fenced_probe_script(text, app_dirs),
            None => runtime_install::probe_script(record.as_deref(), target.is_local, app_dirs),
        };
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
        let mut facts = runtime_install::parse_probe(&out.stdout);
        if let Some(text) = &own_record {
            // Not as the script printed it, because an agent can have added to that.
            facts.record = runtime_install::parse_record(text);
        }
        let login_path = match &facts.record {
            Some(record) => Some(record.login_path.clone()),
            // This host's own PATH is its login-shell PATH (goat2-host hydrates it at start).
            None if target.is_local => std::env::var("PATH").ok().filter(|p| !p.is_empty()),
            None => None,
        };
        Ok((facts, login_path))
    }

    /// Resolves a local runtime command into `(program, lead_args)` without invoking a shell.
    /// On Windows, `.cmd`/`.bat` shims must resolve through `windows_shim::resolve_on_host`
    /// (never falling back to spawning `cmd.exe`), and `.ps1` scripts are refused.
    pub(super) fn resolve_local_executable(
        &self,
        target: &FleetTarget,
        command: &str,
        login_path: Option<&str>,
    ) -> Result<(PathBuf, Vec<std::ffi::OsString>), String> {
        let cmd_path = std::path::Path::new(command);
        if !self.windows_local(target) {
            return Ok((cmd_path.to_path_buf(), Vec::new()));
        }
        let ext = cmd_path
            .extension()
            .and_then(std::ffi::OsStr::to_str)
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        match ext.as_str() {
            "cmd" | "bat" => {
                let pathext = self
                    .windows_path
                    .as_ref()
                    .and_then(|(_, pe)| pe.clone())
                    .or_else(|| std::env::var_os("PATHEXT"));
                goat2_engine_api::windows_shim::resolve_on_host(
                    cmd_path,
                    login_path.map(std::ffi::OsStr::new),
                    pathext.as_deref(),
                )
                .map(|launch| launch.into_parts())
                .ok_or_else(|| {
                    "its Windows shim target is missing or could not be resolved without invoking a shell"
                        .to_owned()
                })
            }
            "ps1" => Err("GOAT does not invoke PowerShell scripts".to_owned()),
            "exe" | "com" => Ok((cmd_path.to_path_buf(), Vec::new())),
            _ if cfg!(windows) => Err(
                "GOAT starts only native .exe/.com binaries or resolved .cmd shims on Windows"
                    .to_owned(),
            ),
            _ => Ok((cmd_path.to_path_buf(), Vec::new())),
        }
    }

    /// Runs a local runtime command directly with argv (no shell, host env scrubbed, null stdin,
    /// no console window, behind the Vault fence when active), returning `Err((why, timed_out))`.
    pub(super) async fn run_local_direct_command(
        &self,
        target: &FleetTarget,
        command: &str,
        args: &[&str],
        login_path: Option<&str>,
        timeout: Duration,
    ) -> Result<ScriptOutput, (String, bool)> {
        let (program, lead) = self
            .resolve_local_executable(target, command, login_path)
            .map_err(|e| (e, false))?;
        let mut cmd = crate::service::runtime_install_windows::native_command(&program);
        cmd.args(&lead).args(args).kill_on_drop(true);
        if let Some(path) = login_path {
            cmd.env("PATH", path);
        }
        if let Some(home) = &self.runtime_home {
            cmd.env("HOME", home);
            if self.windows_local(target) {
                cmd.env("USERPROFILE", home);
            }
        }
        let output = tokio::time::timeout(
            timeout,
            goat2_host_kit::fenced_start::output_behind_fence(&mut cmd),
        )
        .await
        .map_err(|_| (format!("timed out after {}s", timeout.as_secs()), true))?
        .map_err(|e| (format!("could not start command: {e}"), false))?;
        Ok(ScriptOutput::from(output))
    }

    /// Queries an installed Grok CLI for its latest available version via
    /// `grok update --check --json` (no shell locally, bounded timeout, cached in `version_cache`).
    pub(super) async fn probe_grok_latest_version(
        &self,
        target: &FleetTarget,
        install: &RuntimeInstall,
        current: Option<&str>,
        login_path: Option<&str>,
    ) -> Result<String, String> {
        let cache_key = format!(
            "runtime:grok:{}:{}:{}",
            target.id,
            install.command,
            current.unwrap_or("")
        );
        if let Some(hit) = self.cached_version(&cache_key) {
            return hit.ok_or_else(|| GROK_CHECK_UNSUPPORTED_REASON.to_owned());
        }
        let timeout = Duration::from_secs(8).min(self.command_timeout);
        let run = if target.is_local {
            self.run_local_direct_command(
                target,
                &install.command,
                &["update", "--check", "--json"],
                login_path,
                timeout,
            )
            .await
        } else {
            let command = runtime_install::sh_quote(&install.command);
            let path = login_path
                .map(|p| format!("PATH={}; export PATH\n", runtime_install::sh_quote(p)))
                .unwrap_or_default();
            let script = format!("{path}{command} update --check --json </dev/null\n");
            self.run_runtime_script(target, &script, timeout)
                .await
                .map_err(|e| {
                    let timed_out = e.contains("timed out");
                    (e, timed_out)
                })
        };
        let out = match run {
            Ok(out) => out,
            Err((why, true)) => {
                // Do not cache transient timeouts as unsupported legacy builds.
                return Err(format!(
                    "Could not check the latest Grok version (grok update --check --json {why}); check again."
                ));
            }
            Err((why, false)) => {
                let sanitized = crate::ssh::host_prepare::command_output_text(
                    &why,
                    None,
                    MAX_VERSION_DIAGNOSTIC_BYTES,
                );
                return Err(format!(
                    "Could not check the latest Grok version (grok update --check --json failed: {sanitized}); check again."
                ));
            }
        };
        let resolved = if out.code == Some(0) {
            parse_grok_update_check(&out.stdout).and_then(|check| {
                if check.update_available == Some(false) {
                    current
                        .map(str::to_owned)
                        .or(check.current_version)
                        .or(check.latest_version)
                } else {
                    check.latest_version
                }
            })
        } else {
            None
        };
        self.store_cached_version(cache_key, resolved.clone());
        resolved.ok_or_else(|| GROK_CHECK_UNSUPPORTED_REASON.to_owned())
    }

    /// Runs a single bounded `--version` probe to capture a sanitized, length-bounded diagnostic
    /// line when the main discovery probe could not read a runtime's version (e.g. broken npx shim).
    pub(super) async fn probe_version_diagnostic(
        &self,
        target: &FleetTarget,
        install: &RuntimeInstall,
        login_path: Option<&str>,
        timeout: Duration,
    ) -> Option<String> {
        let result = if target.is_local {
            self.run_local_direct_command(
                target,
                &install.command,
                &["--version"],
                login_path,
                timeout,
            )
            .await
            .map_err(|(why, _)| why)
        } else {
            let login_path = login_path?;
            let script = runtime_install::version_command(install, login_path);
            self.run_runtime_script(target, &script, timeout).await
        };
        match result {
            Ok(out) => {
                let stderr = if target.is_local {
                    out.stderr
                } else {
                    out.stderr
                        .lines()
                        .filter(|line| {
                            let lower = line.trim().to_ascii_lowercase();
                            !lower.starts_with("no such identity:")
                                && !lower.starts_with("warning: permanently added ")
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                version_read_diagnostic(&stderr, &out.stdout)
            }
            Err(err) => {
                let sanitized = crate::ssh::host_prepare::command_output_text(
                    &err,
                    None,
                    MAX_VERSION_DIAGNOSTIC_BYTES,
                );
                (!sanitized.is_empty()).then_some(sanitized)
            }
        }
    }

    /// Resolves one probed runtime install's latest version and optional broken-shim diagnostic,
    /// then turns it into a [`RuntimeProbeSnapshot`].
    // discipline-allow: suppression-reason internal helper bundles per-runtime probe inputs from probe_runtimes
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn build_probed_runtime_snapshot(
        &self,
        target: &FleetTarget,
        install: &RuntimeInstall,
        current: Option<String>,
        platform: Option<RuntimePlatform>,
        login_path: Option<&str>,
        desktop_latest: &HashMap<String, String>,
        role: &RoleRead,
        diagnostic_deadline: tokio::time::Instant,
    ) -> RuntimeProbeSnapshot {
        let latest: Result<String, String> = match desktop_latest.get(&install.row) {
            Some(latest) => Ok(latest.clone()),
            // Its version is a link protocol, which no release feed publishes.
            None if matches!(
                install.kind,
                runtime_install::InstallKind::OpenCodexLinkChild(_)
            ) =>
            {
                Err(crate::service::fleet_latest::LatestVersionMiss::NoFeed
                    .reason()
                    .to_owned())
            }
            None if install.runtime == "grok"
                && !matches!(install.kind, runtime_install::InstallKind::OtherProgram(_))
                && current.is_some() =>
            {
                self.probe_grok_latest_version(target, install, current.as_deref(), login_path)
                    .await
            }
            None => self
                .fetch_latest_runtime_version(&install.runtime, platform)
                .await
                .map_err(|miss| miss.reason().to_owned()),
        };
        let version_diagnostic = if current.is_none()
            && !install.empty_version_exit_zero
            && install.version_text.is_empty()
            && install.refusal().is_none()
            && !matches!(
                install.kind,
                runtime_install::InstallKind::OtherProgram(_)
                    | runtime_install::InstallKind::OpenCodexDesktop
                    | runtime_install::InstallKind::OpenCodexLinkChild(_)
            )
            && login_path.is_some()
        {
            let remaining =
                diagnostic_deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining >= Duration::from_millis(200) {
                self.probe_version_diagnostic(
                    target,
                    install,
                    login_path,
                    Duration::from_secs(4).min(remaining),
                )
                .await
            } else {
                None
            }
        } else {
            None
        };
        install_snapshot_with_details(
            install,
            current,
            latest,
            login_path.is_some(),
            role,
            version_diagnostic.as_deref(),
        )
    }

    /// Inspects local `~/.opencodex` metadata files fail-closed (never following symlinks,
    /// enforcing bounded reads, and returning `Unreadable` on any non-`NotFound` I/O error).
    fn inspect_local_opencodex_dir(&self) -> DiskOpenCodexState {
        let dir = if let Some(home) = &self.runtime_home {
            // Tests inject `runtime_home`; never leak the developer's real `OPENCODEX_HOME`.
            home.join(".opencodex")
        } else if let Some(env_dir) = std::env::var_os("OPENCODEX_HOME").filter(|v| !v.is_empty()) {
            let path = PathBuf::from(env_dir);
            if !path.is_absolute() {
                return DiskOpenCodexState {
                    dir_readable: false,
                    config: DiskConfigState::Unreadable,
                    child_links: DiskProbeState::Unreadable,
                    home_links: DiskProbeState::Unreadable,
                };
            }
            path
        } else if let Some(home) = goat2_engine_api::install_lock::user_home() {
            home.join(".opencodex")
        } else {
            return DiskOpenCodexState {
                dir_readable: false,
                config: DiskConfigState::Unreadable,
                child_links: DiskProbeState::Unreadable,
                home_links: DiskProbeState::Unreadable,
            };
        };

        match std::fs::symlink_metadata(&dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return DiskOpenCodexState {
                    dir_readable: true,
                    config: DiskConfigState::Absent,
                    child_links: DiskProbeState::Absent,
                    home_links: DiskProbeState::Absent,
                };
            }
            Err(_) => {
                return DiskOpenCodexState {
                    dir_readable: false,
                    config: DiskConfigState::Unreadable,
                    child_links: DiskProbeState::Unreadable,
                    home_links: DiskProbeState::Unreadable,
                };
            }
            Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
                return DiskOpenCodexState {
                    dir_readable: false,
                    config: DiskConfigState::Unreadable,
                    child_links: DiskProbeState::Unreadable,
                    home_links: DiskProbeState::Unreadable,
                };
            }
            Ok(_) => {}
        }

        let read_bounded_json = |path: &std::path::Path| -> DiskConfigState {
            use std::io::Read;
            match std::fs::symlink_metadata(path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => DiskConfigState::Absent,
                Err(_) => DiskConfigState::Unreadable,
                Ok(meta)
                    if meta.file_type().is_symlink()
                        || !meta.is_file()
                        || meta.len() > MAX_OPENCODEX_CONFIG_BYTES =>
                {
                    DiskConfigState::Unreadable
                }
                Ok(_) => match std::fs::File::open(path) {
                    Ok(file) => {
                        let mut bytes = Vec::new();
                        if file
                            .take(MAX_OPENCODEX_CONFIG_BYTES + 1)
                            .read_to_end(&mut bytes)
                            .is_err()
                            || (bytes.len() as u64) > MAX_OPENCODEX_CONFIG_BYTES
                        {
                            return DiskConfigState::Unreadable;
                        }
                        match serde_json::from_slice::<serde_json::Value>(&bytes) {
                            Ok(val) if val.is_object() => DiskConfigState::Parsed(val),
                            _ => DiskConfigState::Unreadable,
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => DiskConfigState::Absent,
                    Err(_) => DiskConfigState::Unreadable,
                },
            }
        };

        let config = read_bounded_json(&dir.join("config.json"));

        // Child link artifacts: any entry in `ocx-homes/` or any non-diagnostics file in `link/`.
        let child_links = {
            let mut state = DiskProbeState::Absent;
            let ocx_homes = dir.join("ocx-homes");
            match std::fs::symlink_metadata(&ocx_homes) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => state = DiskProbeState::Unreadable,
                Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
                    state = DiskProbeState::Unreadable;
                }
                Ok(_) => match std::fs::read_dir(&ocx_homes) {
                    Ok(mut entries) => match entries.next() {
                        Some(Ok(_)) => state = DiskProbeState::Present,
                        Some(Err(_)) => state = DiskProbeState::Unreadable,
                        None => {}
                    },
                    Err(_) => state = DiskProbeState::Unreadable,
                },
            }
            if state != DiskProbeState::Unreadable {
                let link_dir = dir.join("link");
                match std::fs::symlink_metadata(&link_dir) {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => state = DiskProbeState::Unreadable,
                    Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
                        state = DiskProbeState::Unreadable;
                    }
                    Ok(_) => match std::fs::read_dir(&link_dir) {
                        Ok(entries) => {
                            for entry in entries {
                                match entry {
                                    Ok(entry) => {
                                        let name = entry.file_name();
                                        let name = name.to_string_lossy();
                                        if !name.starts_with("diagnostics")
                                            && name != "apply-lock.sqlite"
                                        {
                                            state = DiskProbeState::Present;
                                            break;
                                        }
                                    }
                                    Err(_) => {
                                        state = DiskProbeState::Unreadable;
                                        break;
                                    }
                                }
                            }
                        }
                        Err(_) => state = DiskProbeState::Unreadable,
                    },
                }
            }
            state
        };

        // Home link artifacts: `hub-state.json` with active links, listener state, or role.
        let home_links = match read_bounded_json(&dir.join("hub-state.json")) {
            DiskConfigState::Absent => DiskProbeState::Absent,
            DiskConfigState::Unreadable => DiskProbeState::Unreadable,
            DiskConfigState::Parsed(val) => parse_hub_state_home_links(&val),
        };

        DiskOpenCodexState {
            dir_readable: true,
            config,
            child_links,
            home_links,
        }
    }

    /// The OpenCodex Home/Child role, read from the machine's OpenCodex command.
    pub(super) async fn opencodex_role(
        &self,
        target: &FleetTarget,
        install: &RuntimeInstall,
        login_path: Option<&str>,
    ) -> RoleRead {
        let (read, timed_out) = if self.windows_local(target) {
            let res = self.opencodex_role_windows(install, login_path).await;
            let timed_out = matches!(&res, RoleRead::Unknown(why) if why.contains("in time"));
            (res, timed_out)
        } else {
            self.opencodex_role_sh(target, install, login_path).await
        };
        if !matches!(read, RoleRead::Unknown(_)) || timed_out || !is_role_fallback_eligible(&read) {
            return read;
        }
        // Fail closed under Vault fence (agent-writable home) and over SSH (where daemon
        // OPENCODEX_HOME may differ from login shell). On local unfenced hosts, check on-disk
        // OpenCodex state to safely classify or unblock legacy pre-Remote-Link installs (e.g. 2.5.4).
        if target.is_local && goat2_engine_api::vault_fence::active().is_none() {
            let disk = self.inspect_local_opencodex_dir();
            if let Some(resolved) = read_opencodex_role_from_disk(&disk, &install.version_text) {
                return resolved;
            }
        }
        read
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
    ) -> (RoleRead, bool) {
        let command = runtime_install::sh_quote(&install.command);
        let path = login_path
            .map(|p| format!("PATH={}; export PATH\n", runtime_install::sh_quote(p)))
            .unwrap_or_default();
        let step_timeout = Duration::from_secs(10).min(self.command_timeout);
        let mut last = RoleRead::Unknown("no OpenCodex command to ask".into());
        for subcmd in ["link status --json", "status --json"] {
            let script = format!("{path}{command} {subcmd} </dev/null 2>/dev/null\n");
            match self.run_runtime_script(target, &script, step_timeout).await {
                Ok(out) => {
                    last = read_opencodex_role(out.code == Some(0), &out.stdout);
                    if !is_role_fallback_eligible(&last) {
                        return (last, false);
                    }
                }
                Err(err) => {
                    let timed_out = err.contains("timed out");
                    return (RoleRead::Unknown(err), timed_out);
                }
            }
        }
        (last, false)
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

/// The longest an update command GOAT stopped waiting for keeps this machine's admission closed
/// ([FleetBackend::local_updates_settled]).
pub(super) const INSTALLER_HOLD_MAX: Duration = Duration::from_secs(2 * 60 * 60);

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

pub(super) const GROK_CHECK_UNSUPPORTED_REASON: &str = "Could not check the latest Grok version (this Grok CLI install did not return JSON from grok update --check --json; older Grok builds do not support it).";

/// The row a probed install becomes: offered only when its kind has an update channel, the
/// machine's login PATH is known, its version was read and a newer one is published.
#[cfg(test)]
pub(super) fn install_snapshot(
    install: &RuntimeInstall,
    current: Option<String>,
    latest: Result<String, LatestVersionMiss>,
    login_path_known: bool,
    role: &RoleRead,
) -> RuntimeProbeSnapshot {
    install_snapshot_with_details(
        install,
        current,
        latest.map_err(|miss| miss.reason().to_owned()),
        login_path_known,
        role,
        None,
    )
}

/// [`install_snapshot`] with an arbitrary latest-version failure reason (such as Grok's CLI check
/// degradation) and an optional sanitized broken-shim version-read diagnostic.
pub(super) fn install_snapshot_with_details(
    install: &RuntimeInstall,
    current: Option<String>,
    latest: Result<String, String>,
    login_path_known: bool,
    role: &RoleRead,
    version_diagnostic: Option<&str>,
) -> RuntimeProbeSnapshot {
    let other_program = matches!(install.kind, runtime_install::InstallKind::OtherProgram(_));
    let current = if other_program { None } else { current };
    let available = if other_program {
        None
    } else {
        latest.as_ref().ok().cloned()
    };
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
            Some(if install.empty_version_exit_zero {
                format!(
                    "{} returned empty version output (exit 0; the binary may be damaged or unsigned), so GOAT will not update it.",
                    install.command
                )
            } else {
                let diag = version_diagnostic
                    .map(str::to_owned)
                    .or_else(|| version_read_diagnostic("", &install.version_text));
                match diag {
                    Some(diag) => format!(
                        "GOAT could not read the version of {}, so it will not update it ({diag}).",
                        install.command
                    ),
                    None => format!(
                        "GOAT could not read the version of {}, so it will not update it.",
                        install.command
                    ),
                }
            }),
        )
    } else if let Err(miss) = latest {
        (false, Some(miss))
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
    matches!(base.as_str(), "ocx" | "ocx.exe" | "ocx.cmd")
}

pub(super) fn same_version(a: &str, b: &str) -> bool {
    a.trim().trim_start_matches('v') == b.trim().trim_start_matches('v')
}

pub(super) fn ssh_has_route(host: &str, config: &str) -> bool {
    config.lines().any(|line| {
        let mut words = line.split_whitespace();
        match (words.next(), words.next()) {
            (Some("proxycommand" | "proxyjump"), Some(value)) => {
                !value.eq_ignore_ascii_case("none")
            }
            (Some("hostname"), Some(value)) => !value.eq_ignore_ascii_case(host),
            _ => false,
        }
    })
}
