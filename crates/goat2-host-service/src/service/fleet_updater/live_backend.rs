//! The live fleet backend's own methods, script output and the OpenCodex update plan helpers.

mod opencodex;
mod probes;
mod server_update;
mod versions;

use super::*;

pub(super) use opencodex::{OcxPlan, ocx_update_failure, runs_ocx, unknown_role_reason};
#[cfg(test)]
pub(super) use probes::install_snapshot;
pub(super) use probes::{NO_LOGIN_PATH, install_snapshot_with_details};
pub(super) use server_update::INSTALLER_HOLD_MAX;
pub(super) use versions::same_version;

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

    fn build_fleet_ssh_command(host: &str, remote_cmd: &str) -> Result<Command, String> {
        if !is_valid_ssh_host_alias(host) {
            return Err(format!("invalid SSH host alias: {host}"));
        }
        crate::ssh::pin::secure_all_in(None)?;
        let ssh = crate::ssh::host_key::openssh_program("ssh").map_err(|e| e.to_string())?;
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let mut cmd = Command::new(ssh);
        cmd.no_console_window();
        goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
        cmd.env("SSH_ASKPASS", "")
            .env("SSH_ASKPASS_REQUIRE", "never")
            .args(crate::ssh::host_key::PROBE_FLOOR)
            .args([
                "-o",
                "StrictHostKeyChecking=yes",
                "-o",
                "PasswordAuthentication=no",
                "-o",
                "KbdInteractiveAuthentication=no",
                "--",
                host,
                remote_cmd,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        Ok(cmd)
    }

    pub(super) async fn run_ssh_command(
        &self,
        host: &str,
        remote_cmd: &str,
        timeout: Duration,
    ) -> Result<(bool, String, String), String> {
        let mut cmd = Self::build_fleet_ssh_command(host, remote_cmd)?;
        cmd.kill_on_drop(true);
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
            // The remote login shell runs `sh -c '<script>'`, whatever shell it is.
            let remote = format!("sh -c {}", runtime_install::sh_quote(script));
            Self::build_fleet_ssh_command(&target.host, &remote)?
        };
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        Ok(cmd)
    }

    /// [Self::runtime_command] for a script that only reads. On another machine it ends itself, because what stops here is only ssh.
    pub(super) fn reading_command(
        &self,
        target: &FleetTarget,
        script: &str,
        timeout: Duration,
    ) -> Result<Command, String> {
        if target.is_local {
            return self.runtime_command(target, script);
        }
        self.runtime_command(target, &runtime_install::ends_itself(script, timeout))
    }

    /// Runs a read-only runtime script (probe, version, role), stopped at `timeout`. On this machine it starts whatever has the
    /// name of a runtime, which agents can have put there, so with a Vault fence it runs behind it.
    pub(super) async fn run_runtime_script(
        &self,
        target: &FleetTarget,
        script: &str,
        timeout: Duration,
    ) -> Result<ScriptOutput, String> {
        let mut cmd = self.reading_command(target, script, timeout)?;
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

/// A step only a POSIX shell runs (OpenCodex's role, sync and plan) asked of this Windows machine.
pub(super) const WINDOWS_SH: &str =
    "This step runs through sh, which Windows does not have; run it on that machine.";
/// A Windows machine reached over SSH: its runtimes are checked by its own GOAT (this check runs
/// POSIX shell commands there).
pub(super) const REMOTE_WINDOWS: &str = "GOAT checks a Windows machine's runtimes on that machine (its own GOAT does it); over SSH there is no sh to run the check.";

pub(super) fn where_label(target: &FleetTarget) -> String {
    if target.is_local {
        "this machine".to_owned()
    } else {
        format!("`{}`", target.host)
    }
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
