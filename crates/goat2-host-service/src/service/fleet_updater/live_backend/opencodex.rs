//! OpenCodex plan/result parsing, Home/Child role detection, and fail-closed local `~/.opencodex`
//! directory inspection.

use super::super::*;

fn unreadable_disk_state() -> DiskOpenCodexState {
    DiskOpenCodexState {
        dir_readable: false,
        config: DiskConfigState::Unreadable,
        child_links: DiskProbeState::Unreadable,
        home_links: DiskProbeState::Unreadable,
    }
}

fn read_bounded_opencodex_json(path: &std::path::Path) -> DiskConfigState {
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
}

impl LiveFleetBackend {
    /// OpenCodex's read-only plan for updating `install` to `version` (`ocx update --plan --json`):
    /// the token to bind the update to, or why it must not start.
    pub(in crate::service::fleet_updater) async fn opencodex_plan(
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

    /// Inspects local `~/.opencodex` metadata files fail-closed (never following symlinks,
    /// enforcing bounded reads, and returning `Unreadable` on any non-`NotFound` I/O error).
    fn inspect_local_opencodex_dir(&self) -> DiskOpenCodexState {
        let dir = if let Some(home) = &self.runtime_home {
            // Tests inject `runtime_home`; never leak the developer's real `OPENCODEX_HOME`.
            home.join(".opencodex")
        } else if let Some(env_dir) = std::env::var_os("OPENCODEX_HOME").filter(|v| !v.is_empty()) {
            let path = PathBuf::from(env_dir);
            if !path.is_absolute() {
                return unreadable_disk_state();
            }
            path
        } else if let Some(home) = goat2_engine_api::install_lock::user_home() {
            home.join(".opencodex")
        } else {
            return unreadable_disk_state();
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
            Err(_) => return unreadable_disk_state(),
            Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
                return unreadable_disk_state();
            }
            Ok(_) => {}
        }

        let config = read_bounded_opencodex_json(&dir.join("config.json"));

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
        let home_links = match read_bounded_opencodex_json(&dir.join("hub-state.json")) {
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
    pub(in crate::service::fleet_updater) async fn opencodex_role(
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

    pub(in crate::service::fleet_updater) async fn opencodex_role_sh(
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

/// What OpenCodex's plan allows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::service::fleet_updater) enum OcxPlan {
    /// Start the update, bound to this plan token.
    Apply(String),
    /// Already on the version.
    UpToDate,
}

/// Reads `ocx update --plan --json` (`ocx.update.plan/1`): an update OpenCodex reports in flight, a
/// refusal or a missing or malformed token stops it; Err is the reason, redacted and bounded.
pub(in crate::service::fleet_updater) fn read_ocx_plan(stdout: &str) -> Result<OcxPlan, String> {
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
pub(in crate::service::fleet_updater) fn ocx_result(stdout: &str) -> Option<serde_json::Value> {
    stdout
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line.trim()).ok())
        .find(|v| {
            v.get("schema").and_then(serde_json::Value::as_str) == Some("ocx.update.result/1")
        })
}

/// A string field of that object, redacted and bounded.
pub(in crate::service::fleet_updater) fn ocx_result_field(
    result: &Option<serde_json::Value>,
    key: &str,
) -> Option<String> {
    result
        .as_ref()
        .and_then(|v| v.get(key))
        .and_then(serde_json::Value::as_str)
        .map(|s| crate::ssh::host_prepare::command_output_text(s, None, 64))
}

/// What a failed OpenCodex pinned update means, from its exit code and its one `ocx.update.result/1`
/// JSON object (OpenCodex `update.orchestrated/1`): 10 refused before any change, 11 failed with
/// the previous version verified active, 12 unverified or still running, 64 invalid usage.
pub(in crate::service::fleet_updater) fn ocx_update_failure(out: &ScriptOutput) -> String {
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

pub(in crate::service::fleet_updater) fn unknown_role_reason(why: &str) -> String {
    format!(
        "GOAT could not read this machine's OpenCodex role, Home or Child ({why}), so it does not update it outside the Home-first order; check again."
    )
}

/// Whether the install's command is an `ocx` to run (an app bundle row is not).
pub(in crate::service::fleet_updater) fn runs_ocx(install: &RuntimeInstall) -> bool {
    let base = install
        .command
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(base.as_str(), "ocx" | "ocx.exe" | "ocx.cmd")
}
