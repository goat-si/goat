//! Runtime discovery probes, Windows shim resolution, Grok/version diagnostics, and snapshot
//! construction for [`LiveFleetBackend`].

use super::super::*;

pub(in crate::service::fleet_updater) const NO_LOGIN_PATH: &str = "GOAT on this machine has not recorded its login-shell PATH yet (it records it when it starts), so runtimes there cannot be updated from here; update GOAT on that machine, then check again.";

pub(in crate::service::fleet_updater) const GROK_CHECK_UNSUPPORTED_REASON: &str = "Could not check the latest Grok version (this Grok CLI install did not return JSON from grok update --check --json; older Grok builds do not support it).";

impl LiveFleetBackend {
    /// What the probe script found on `target`, and the login PATH updates there run under
    /// (None for a remote machine whose GOAT never recorded one).
    pub(in crate::service::fleet_updater) async fn runtime_facts(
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

    /// This Windows machine's runtimes, found in-process (runtime_install_windows), and the PATH
    /// updates run under: the serving host's recorded PATH, else this process's own.
    pub(in crate::service::fleet_updater) async fn windows_runtime_facts(
        &self,
    ) -> (ProbeFacts, Option<String>) {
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

    /// Resolves a local runtime command into `(program, lead_args)` without invoking a shell.
    /// On Windows, `.cmd`/`.bat` shims must resolve through `windows_shim::resolve_on_host`
    /// (never falling back to spawning `cmd.exe`), and `.ps1` scripts are refused.
    pub(in crate::service::fleet_updater) fn resolve_local_executable(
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
    pub(in crate::service::fleet_updater) async fn run_local_direct_command(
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
    pub(in crate::service::fleet_updater) async fn probe_grok_latest_version(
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
    pub(in crate::service::fleet_updater) async fn probe_version_diagnostic(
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

    /// What the row of a probed install needs besides the probe: its latest version, and why a broken shim has no version.
    pub(in crate::service::fleet_updater) async fn probed_details(
        &self,
        target: &FleetTarget,
        install: &RuntimeInstall,
        current: Option<&str>,
        platform: Option<RuntimePlatform>,
        login_path: Option<&str>,
        desktop_latest: Option<String>,
    ) -> (Result<String, String>, Option<String>) {
        let latest: Result<String, String> = match desktop_latest {
            Some(latest) => Ok(latest),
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
            None if install.runtime == "grok" && current.is_some() => {
                self.probe_grok_latest_version(target, install, current, login_path)
                    .await
            }
            None => self
                .fetch_latest_runtime_version(&install.runtime, platform)
                .await
                .map_err(|miss| miss.reason().to_owned()),
        };
        let version_diagnostic = if current.is_none()
            && install.no_version == runtime_install::NoVersion::Unsaid
            && install.version_text.is_empty()
            && install.refusal().is_none()
            && !matches!(
                install.kind,
                runtime_install::InstallKind::OpenCodexDesktop
                    | runtime_install::InstallKind::OpenCodexLinkChild(_)
            )
            && login_path.is_some()
        {
            let timeout = Duration::from_secs(4).min(self.command_timeout);
            self.probe_version_diagnostic(target, install, login_path, timeout)
                .await
        } else {
            None
        };
        (latest, version_diagnostic)
    }
}

/// The row a probed install becomes: offered only when its kind has an update channel, the
/// machine's login PATH is known, its version was read and a newer one is published.
#[cfg(test)]
pub(in crate::service::fleet_updater) fn install_snapshot(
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
pub(in crate::service::fleet_updater) fn install_snapshot_with_details(
    install: &RuntimeInstall,
    current: Option<String>,
    latest: Result<String, String>,
    login_path_known: bool,
    role: &RoleRead,
    version_diagnostic: Option<&str>,
) -> RuntimeProbeSnapshot {
    let available = latest.as_ref().ok().cloned();
    let update_avail = runtime_update_available(current.as_deref(), available.as_deref());
    // A machine whose OpenCodex role is unknown may be a Child: no update outside Home-first order.
    let role = (install.row == OPENCODEX_RUNTIME).then_some(role);
    let unknown_role = role.and_then(RoleRead::unknown).map(unknown_role_reason);
    // What else speaks against an update can be wrong for a program that said nothing.
    let silent = match install.no_version {
        _ if current.is_some() => None,
        runtime_install::NoVersion::Late => Some(format!(
            "The version of {} is unknown, so GOAT will not update it. It did not answer in time, and GOAT ended the check.",
            install.command
        )),
        runtime_install::NoVersion::Busy => Some(format!(
            "The version of {} is unknown, so GOAT will not update it. Another version check of it still runs on that machine. Check again in a minute. If it still runs then, end it or restart the machine.",
            install.command
        )),
        runtime_install::NoVersion::Held => Some(format!(
            "macOS has not been told yet whether {} may be opened, so GOAT does not start it and cannot read its version. {}",
            install.command,
            runtime_install::HOW_TO_ALLOW
        )),
        runtime_install::NoVersion::Empty | runtime_install::NoVersion::Unsaid => None,
    };
    let refusal = silent.or_else(|| install.refusal()).or(unknown_role);
    let (selectable, reason) = if current.is_some() && available.is_some() && !update_avail {
        (false, Some("up_to_date".to_owned()))
    } else if let Some(why) = refusal {
        (false, Some(why))
    } else if !login_path_known {
        (false, Some(NO_LOGIN_PATH.to_owned()))
    } else if current.is_none() {
        (
            false,
            Some(if install.no_version == runtime_install::NoVersion::Empty {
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
        open_codex_role: role.cloned(),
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
