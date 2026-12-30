use super::super::live_backend_fence::FencedUpdate;
use super::super::*;

impl LiveFleetBackend {
    pub(super) async fn apply_server_update_impl(
        &self,
        target: &FleetTarget,
        entry: &FleetServerUpdateEntry,
    ) -> Result<ApplyStepOutcome, String> {
        self.refuse_while_restarting()?;
        let Some(version_arg) = entry
            .available_version
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        else {
            return Err(
                "latest server release version is unknown; cannot apply update".to_string(),
            );
        };
        if !entry.update_available {
            return Ok(ApplyStepOutcome {
                status: FleetApplyItemStatus::AlreadyCurrent,
                from_version: entry.current_version.clone(),
                to_version: entry.current_version.clone(),
            });
        }
        if entry.kind == FleetServerKind::DesktopApp {
            return Err(
                "desktop app updates must be applied by the desktop app updater".to_string(),
            );
        }

        let Some(ref base_url) = self.release_base_url else {
            return Err("release base URL is not configured".to_string());
        };
        crate::update::validate_release_base_url(base_url)?;

        let apply_timeout = Duration::from_secs(120);
        if target.is_local {
            // Staged now; the restart onto it starts once the whole apply is done, right before it answers.
            self.stage_own_server(base_url, version_arg, apply_timeout)
                .await?;
        } else {
            let remote_base_url = crate::update::resolve_installer_base_url(base_url)?;
            let prep_req = crate::ssh::host_prepare::SshHostPrepareRequest {
                host: target.host.clone(),
                base_url: Some(remote_base_url),
                version: Some(version_arg.to_owned()),
                force_upgrade: true,
                ..Default::default()
            };
            let prep_cfg = remote_update_prepare_config();
            let prep_res = crate::ssh::host_prepare::prepare_host_with_config(
                &crate::ssh::host_prepare::ProcessSshTransport::default(),
                &prep_req,
                &prep_cfg,
            )
            .await;
            if prep_res.status != goat2_contracts::SshHostPrepareStatus::Ready {
                return Err(format!(
                    "remote server update failed on `{}` ({:?}): {}",
                    target.host,
                    prep_res.stage,
                    prep_res
                        .error
                        .unwrap_or_else(|| "host prepare did not reach ready state".to_owned())
                ));
            }
        }

        Ok(ApplyStepOutcome {
            status: FleetApplyItemStatus::Updated,
            from_version: entry.current_version.clone(),
            to_version: entry.available_version.clone(),
        })
    }

    pub(super) async fn apply_runtime_update_impl(
        &self,
        target: &FleetTarget,
        entry: &FleetRuntimeUpdateEntry,
    ) -> Result<ApplyStepOutcome, String> {
        self.refuse_while_restarting()?;
        let Some(version) = entry
            .available_version
            .as_deref()
            .filter(|v| is_valid_version_string(v))
        else {
            return Err(format!(
                "latest version for `{}` is unknown; cannot apply update",
                entry.runtime
            ));
        };
        if !entry.update_available {
            return Ok(ApplyStepOutcome {
                status: FleetApplyItemStatus::AlreadyCurrent,
                from_version: entry.current_version.clone(),
                to_version: entry.current_version.clone(),
            });
        }
        // Every step below shares one budget that ends before the caller's own limit (#4769).
        let budget = Budget::current(self.update_wait + APPLY_OVERHEAD);
        // Probe again: the update runs against the install as it is now, never a stale snapshot.
        let (facts, login_path) = budget
            .run("reading the install again", self.runtime_facts(target))
            .await?;
        let Some(mut install) = runtime_install::installs(&facts)
            .into_iter()
            .find(|i| i.row == entry.runtime)
        else {
            return Err(format!(
                "{} is no longer installed on {}",
                entry.runtime,
                where_label(target)
            ));
        };
        let desktop = tokio::time::timeout_at(
            budget.deadline(),
            self.desktop_headless_check(target, &install, login_path.as_deref()),
        )
        .await
        .ok()
        .flatten();
        promote_desktop(&mut install, desktop.as_ref());
        // An OpenCodex Desktop offered for its own headless update must answer that check again: a
        // stale-runtime offer (Windows exit 2) whose recheck failed would otherwise read the installed
        // version, equal to the offer, as already current while the old runtime still serves.
        let checked_headless = self
            .checked_installs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&(target.id.clone(), entry.runtime.clone()))
            .is_some_and(|(_, identity)| {
                identity.ends_with(&format!(
                    "{:?}",
                    runtime_install::InstallKind::OpenCodexDesktopHeadless
                ))
            });
        if checked_headless
            && install.kind != runtime_install::InstallKind::OpenCodexDesktopHeadless
        {
            return Err(format!(
                "OpenCodex Desktop on {} did not confirm its headless update when checked again; check again",
                where_label(target)
            ));
        }
        let current = extract_version_token(&install.version_text)
            .filter(|_| !install.version_text.is_empty());
        if let Some(now) = current.as_deref()
            && !runtime_update_available(Some(now), Some(version))
        {
            return Ok(ApplyStepOutcome {
                status: FleetApplyItemStatus::AlreadyCurrent,
                from_version: current.clone(),
                to_version: current.clone(),
            });
        }
        if current != entry.current_version {
            return Err(format!(
                "{} on {} changed from {} to {} since the check; check again",
                entry.runtime,
                where_label(target),
                entry.current_version.as_deref().unwrap_or("unknown"),
                current.as_deref().unwrap_or("unknown"),
            ));
        }
        // The same install the check offered: same command, real path and update channel.
        let checked = self
            .checked_installs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&(target.id.clone(), entry.runtime.clone()))
            .cloned();
        if checked != Some((entry.current_version.clone(), install.identity())) {
            return Err(format!(
                "{} on {} is not the install that was checked (it is now {}); check again",
                entry.runtime,
                where_label(target),
                install.command
            ));
        }
        if let Some(why) = install.refusal() {
            return Err(why);
        }
        // OpenCodex updates in Home-first order, so its role is read again: an unknown role or one
        // that is no longer the checked one stops the update.
        if install.row == OPENCODEX_RUNTIME {
            let role = tokio::time::timeout_at(
                budget.deadline(),
                self.opencodex_role(target, &install, login_path.as_deref()),
            )
            .await
            .unwrap_or_else(|_| RoleRead::Unknown(budget.spent("reading its role")));
            match role {
                RoleRead::Unknown(why) => return Err(unknown_role_reason(&why)),
                now if now.role() != entry.open_codex_role => {
                    let name = |role: Option<OpenCodexRole>| match role {
                        Some(OpenCodexRole::Home) => "Home",
                        Some(OpenCodexRole::Child) => "Child",
                        None => "standalone",
                    };
                    return Err(format!(
                        "OpenCodex's role on {} changed from {} to {} since the check; check again",
                        where_label(target),
                        name(entry.open_codex_role),
                        name(now.role())
                    ));
                }
                _ => {}
            }
        }
        let Some(login_path) = login_path else {
            return Err(NO_LOGIN_PATH.to_owned());
        };
        let windows = self.windows_local(target);
        // OpenCodex decides from its own install-local state whether an update may start: its
        // plan reads its on-disk update mutex, lease and marker (updateInFlight), and the update
        // is bound to that plan (--expect-plan), so a second controller, a restarted GOAT or an
        // earlier unverified update (exit 12) never starts another one.
        let plan_token = if matches!(
            install.kind,
            runtime_install::InstallKind::OpenCodexPackage { .. }
        ) {
            match budget
                .run(
                    "ocx update --plan",
                    self.opencodex_plan(target, &install, &login_path, version),
                )
                .await?
            {
                OcxPlan::Apply(token) => Some(token),
                OcxPlan::UpToDate => {
                    return Ok(ApplyStepOutcome {
                        status: FleetApplyItemStatus::AlreadyCurrent,
                        from_version: current.clone(),
                        to_version: current.clone(),
                    });
                }
            }
        } else {
            None
        };
        let fenced = FencedUpdate::begin(target, &install, self.home()).await?;
        let (label, mut out) = self
            .run_runtime_installer(
                target,
                &entry.runtime,
                &install,
                &login_path,
                version,
                plan_token.as_deref(),
                windows,
                &budget,
                fenced.as_ref(),
            )
            .await?;
        // Claude Code's own settings may hold a proxy that no longer runs.
        if out.code != Some(0)
            && let Some(address) =
                runtime_install::loopback_refused(&format!("{}\n{}", out.stderr, out.stdout))
            && let Some(retried) = self
                .claude_direct_retry(
                    target,
                    &install,
                    &login_path,
                    windows,
                    budget.installer_wait(self.update_wait),
                    fenced.as_ref(),
                )
                .await
        {
            out = match retried {
                Ok(retry) if retry.code == Some(0) => retry,
                Ok(retry) => {
                    return Err(format!(
                        "{label} on {} {}",
                        where_label(target),
                        runtime_install::claude_proxy_failure(&address, &retry.failure())
                    ));
                }
                Err(e) => {
                    return Err(format!(
                        "{label} on {} {}",
                        where_label(target),
                        runtime_install::claude_proxy_failure(&address, &e)
                    ));
                }
            };
        }
        if install.kind == runtime_install::InstallKind::OpenCodexDesktopHeadless {
            check_desktop_headless_result(&out)
                .map_err(|why| format!("{label} on {} {why}", where_label(target)))?;
        }
        if out.code != Some(0) {
            if matches!(
                install.kind,
                runtime_install::InstallKind::OpenCodexPackage { .. }
            ) {
                return Err(format!(
                    "{} on {} {}",
                    label,
                    where_label(target),
                    ocx_update_failure(&out)
                ));
            }
            return Err(format!(
                "{} on {} {}",
                label,
                where_label(target),
                out.failure()
            ));
        }
        let after = self
            .read_post_update_version(target, &install, &login_path, windows, &budget, fenced.as_ref())
            .await
            .map_err(|why| {
                format!(
                    "{} finished, but GOAT could not read the version of {} afterwards ({why}); check again",
                    label, install.command
                )
            })?;
        let from = current.unwrap_or_default();
        if same_version(&after, &from) {
            return Err(format!(
                "{} finished, but {} still reports {after}{}",
                label,
                install.command,
                if install.shadowed.is_empty() {
                    String::new()
                } else {
                    format!(
                        " ({}; other copies on the login PATH: {})",
                        if install.first_on_path {
                            "it is first on the login PATH"
                        } else {
                            "it is the copy GOAT's provider runs, not the first on the login PATH"
                        },
                        install.shadowed.join(", ")
                    )
                }
            ));
        }
        // OpenCodex goes to exactly the offered version: a newer release must not move a Child
        // past its Home.
        if install.runtime == OPENCODEX_RUNTIME && !same_version(&after, version) {
            return Err(format!("OpenCodex came up on {after} instead of {version}"));
        }
        // Forward only: never older than before; npm lands on exactly the offer, a self-updater at
        // least on it (#4769).
        moved_forward(&from, &after, version, pinned(&install.kind))
            .map_err(|why| format!("{label} finished, but {} {why}", install.command))?;
        if let Some(fenced) = fenced {
            (fenced.finish(&install).await)
                .map_err(|why| format!("{} is on {after} now. {why}", install.command))?;
        }
        Ok(ApplyStepOutcome {
            status: FleetApplyItemStatus::Updated,
            from_version: Some(from),
            to_version: Some(after),
        })
    }

    #[allow(clippy::too_many_arguments)] // -- internal phase helper factoring installer dispatch out of apply_runtime_update_impl
    async fn run_runtime_installer(
        &self,
        target: &FleetTarget,
        runtime: &str,
        install: &runtime_install::RuntimeInstall,
        login_path: &str,
        version: &str,
        plan_token: Option<&str>,
        windows: bool,
        budget: &Budget,
        fenced: Option<&FencedUpdate>,
    ) -> Result<(String, ScriptOutput), String> {
        let held = || fenced.map(FencedUpdate::hold);
        if windows {
            // Windows: a native program (node.exe with npm-cli.js, or the CLI's own updater),
            // never a shell (runtime_install_windows).
            let native = crate::service::runtime_install_windows::update_command_with_plan(
                install, login_path, version, plan_token,
            )?;
            // npm: the machine's npm lock first, held until the installer ends (#4769). It waits as
            // long as another installer may still be waited for.
            let program = locked_program(install);
            let hold: Option<Box<dyn std::any::Any + Send>> =
                if uses_npm(&install.kind) || program.is_some() {
                    let lock_wait = budget.installer_wait(self.update_wait)?;
                    let lock = match program {
                        Some(program) => self.local_cli_lock(program, lock_wait).await,
                        None => self.local_npm_lock(lock_wait).await,
                    };
                    let lock = lock
                        .map_err(|e| format!("{} on {} {e}", native.label, where_label(target)))?;
                    Some(Box::new((lock, held())))
                } else {
                    held()
                };
            let wait = budget.installer_wait(self.update_wait)?;
            let out = self
                .run_update_child(target, runtime, Ok(native.command()), wait, hold)
                .await
                .map_err(|e| format!("{} on {} {e}", native.label, where_label(target)))?;
            Ok((native.label, out))
        } else {
            let command =
                runtime_install::update_command(install, login_path, version, plan_token)?;
            let wait = budget.installer_wait(self.update_wait)?;
            // npm: run under the machine's npm lock, which the installer process itself holds
            // (#4769). It waits for the lock as long as GOAT waits; an installer that starts later
            // is reported as still running and stays marked as updating until it ends.
            let script = match fenced {
                Some(fenced) => fenced.around(&command.script)?,
                None => command.script.clone(),
            };
            let script = if uses_npm(&install.kind) {
                under_npm_lock(&script, wait)
            } else if let Some(program) = locked_program(install) {
                under_cli_lock(&script, program, wait)
            } else {
                script
            };
            let out = self
                .run_update_script(target, runtime, &script, wait, held())
                .await
                .map_err(|e| format!("{} on {} {e}", command.label, where_label(target)))?;
            Ok((command.label, out))
        }
    }

    async fn read_post_update_version(
        &self,
        target: &FleetTarget,
        install: &runtime_install::RuntimeInstall,
        login_path: &str,
        windows: bool,
        budget: &Budget,
        fenced: Option<&FencedUpdate>,
    ) -> Result<String, String> {
        if windows {
            budget
                .run(
                    "reading the version",
                    crate::service::runtime_install_windows::current_version(install, login_path),
                )
                .await
                .and_then(|text| {
                    extract_version_token(&text).ok_or_else(|| "it printed no version".to_owned())
                })
        } else {
            let check = runtime_install::version_command(install, login_path);
            let read = async {
                match fenced {
                    // Nothing starts behind the fence yet, and nobody could change it since GOAT wrote it.
                    Some(fenced) => {
                        let check = fenced.around(&check)?;
                        self.run_unfenced_script(target, &check, self.command_timeout)
                            .await
                    }
                    None => {
                        self.run_runtime_script(target, &check, self.command_timeout)
                            .await
                    }
                }
            };
            match budget.run("reading the version", read).await {
                Ok(out) if out.code == Some(0) => {
                    // A CLI that prints its version on stderr only (Vite+'s pi) is read there, as the
                    // probe does; with anything on stdout, stdout alone counts (#4769).
                    let text = if out.stdout.trim().is_empty() {
                        &out.stderr
                    } else {
                        &out.stdout
                    };
                    extract_version_token(text)
                        .filter(|_| !text.trim().is_empty())
                        .ok_or_else(|| "it printed no version".to_owned())
                }
                Ok(out) => Err(out.failure()),
                Err(e) => Err(e),
            }
        }
    }
}

/// The host-prepare timeouts of a remote server update, whose worst case stays below
/// FleetUpdaterConfig::apply_timeout (300 s) so a slow update fails with its own stage, never the
/// generic apply timeout. The health wait covers the restarted host and its Pen 2 route coming
/// back, and a keepalive host (Linux without a systemd user manager) restarting within its 30 s.
pub(crate) fn remote_update_prepare_config() -> crate::ssh::host_prepare::SshHostPrepareConfig {
    crate::ssh::host_prepare::SshHostPrepareConfig {
        command_timeout: Duration::from_secs(14),
        transfer_timeout: Duration::from_secs(20),
        install_timeout: Duration::from_secs(90),
        health_wait_timeout: Duration::from_secs(60),
        ..Default::default()
    }
}
