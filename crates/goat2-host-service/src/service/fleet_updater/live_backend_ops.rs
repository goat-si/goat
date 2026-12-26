//! `FleetBackend` for the live backend: discovery, probes and applies.

use super::live_backend_fence::FencedUpdate;
use super::*;

#[async_trait]
impl FleetBackend for LiveFleetBackend {
    async fn ssh_route_configured(&self, host: &str) -> bool {
        if !is_valid_ssh_host_alias(host) {
            return false;
        }
        if crate::ssh::pin::secure_all_in(None).is_err() {
            return false;
        }
        let Ok(ssh) = crate::ssh::host_key::openssh_program("ssh") else {
            return false;
        };
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let mut cmd = Command::new(ssh);
        cmd.no_console_window();
        goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
        cmd.env("SSH_ASKPASS", "")
            .env("SSH_ASKPASS_REQUIRE", "never")
            .args(["-G", "--", host])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let output = tokio::time::timeout(
            Duration::from_secs(5),
            goat2_host_kit::fenced_start::output_behind_fence(&mut cmd),
        )
        .await;
        matches!(
            output,
            Ok(Ok(out)) if out.status.success() && ssh_has_route(host, &String::from_utf8_lossy(&out.stdout))
        )
    }

    fn close_installs(&self) -> bool {
        let running = self
            .running_updates
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if running.is_empty() {
            self.installs_closed
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
        running.is_empty()
    }

    async fn discover_targets(&self, hosts_filter: Option<&[String]>) -> Vec<FleetTarget> {
        let mut targets = vec![FleetTarget {
            id: "local".to_string(),
            host: "local".to_string(),
            machine_label: self.local_host_label.clone(),
            is_local: true,
            platform: current_platform_string(),
            aliases: vec![
                "local".to_string(),
                "localhost".to_string(),
                self.local_host_label.clone(),
            ],
        }];

        targets.extend((self.remote_peers)());

        // Pen members are the fleet; an `~/.ssh/config` host joins only when named exactly.
        let named: HashSet<_> = hosts_filter
            .unwrap_or_default()
            .iter()
            .flat_map(|h| normalize_alias(h))
            .collect();
        if !named.is_empty()
            && let Some(ref ssh_config_path) = self.ssh_config_path
            && let Ok(contents) = tokio::fs::read_to_string(ssh_config_path).await
        {
            let is_named = |a: &String| normalize_alias(a).is_some_and(|k| named.contains(&k));
            for alias in parse_ssh_config_hosts(&contents)
                .into_iter()
                .filter(is_named)
            {
                targets.push(FleetTarget {
                    id: alias.clone(),
                    host: alias.clone(),
                    machine_label: alias.clone(),
                    is_local: false,
                    platform: "unknown".to_string(),
                    aliases: vec![alias],
                });
            }
        }

        filter_targets(deduplicate_targets(targets), hosts_filter)
    }

    async fn probe_server(&self, target: &FleetTarget) -> Result<Vec<ServerProbeSnapshot>, String> {
        if target.is_local {
            let platform = current_platform_string();
            let mut snapshots = Vec::new();

            // Report this host's GOAT 2 desktop app only when an app actively owns this host
            // (`HostOwner::App` with an installed bundle, or `GOAT_DESKTOP_APP_VERSION` injected).
            // A headless `service` host must not emit a ghost DesktopApp row just because an
            // unopened `.app` bundle sits in `/Applications/`.
            let env_desktop_version = std::env::var("GOAT_DESKTOP_APP_VERSION").ok();
            if let Some(desktop_snap) = resolve_local_desktop_snapshot(
                self.host_owner,
                self.desktop_app_path.as_deref(),
                env_desktop_version,
                &platform,
            )
            .await
            {
                snapshots.push(desktop_snap);
            }

            let available_version = self.fetch_latest_server_version().await;
            let update_avail = is_update_available(
                Some(self.local_version.as_str()),
                available_version.as_deref(),
            );
            let (selectable, reason) = if self.release_base_url.is_none() {
                (false, Some("release base URL not configured".to_string()))
            } else if available_version.is_none() {
                (
                    false,
                    Some("unable to determine latest release version".to_string()),
                )
            } else if !update_avail {
                (false, Some("up_to_date".to_string()))
            } else {
                (true, None)
            };

            snapshots.push(ServerProbeSnapshot {
                kind: FleetServerKind::HostServer,
                platform,
                current_version: Some(self.local_version.clone()),
                available_version,
                selectable,
                reason,
            });
            return Ok(snapshots);
        }

        let probe_cmd = "printf '%s\\n%s\\n' \"$(uname -s 2>/dev/null || true)\" \"$(uname -m 2>/dev/null || true)\"; \
                         if command -v goat2-host >/dev/null 2>&1; then goat2-host status 2>/dev/null; else ~/.local/bin/goat2-host status 2>/dev/null; fi";
        let (ok, stdout, stderr) = self
            .run_ssh_command(&target.host, probe_cmd, self.command_timeout)
            .await?;
        let mut lines = stdout.lines();
        let uname_s = lines.next().unwrap_or("");
        let uname_m = lines.next().unwrap_or("");
        let status_raw: String = lines.collect::<Vec<_>>().join("\n");
        let platform = normalize_uname_platform(uname_s, uname_m);
        let current_version = if ok {
            parse_answering_host_status(&status_raw)
        } else {
            Err(())
        };
        let Ok(current_version) = current_version else {
            let detail = failure_detail(&stderr);
            return Err(format!(
                "GOAT server unavailable or status invalid on `{}` (SSH login data directory){}",
                target.host,
                if detail.is_empty() {
                    String::new()
                } else {
                    format!(": {detail}")
                }
            ));
        };
        let available_version = self.fetch_latest_server_version().await;
        let update_avail =
            is_update_available(current_version.as_deref(), available_version.as_deref());
        let (selectable, reason) = if current_version.is_none() {
            (
                false,
                Some("unable to determine running server version".to_string()),
            )
        } else if self.release_base_url.is_none() {
            (false, Some("release base URL not configured".to_string()))
        } else if available_version.is_none() {
            (
                false,
                Some("unable to determine latest release version".to_string()),
            )
        } else if !update_avail {
            (false, Some("up_to_date".to_string()))
        } else {
            (true, None)
        };

        Ok(vec![ServerProbeSnapshot {
            kind: FleetServerKind::HostServer,
            platform,
            current_version,
            available_version,
            selectable,
            reason,
        }])
    }

    async fn probe_runtimes(
        &self,
        target: &FleetTarget,
    ) -> Result<Vec<RuntimeProbeSnapshot>, String> {
        let (facts, login_path) = self.runtime_facts(target).await?;
        let platform = if target.is_local {
            local_platform()
        } else {
            facts.platform
        };
        let mut installs = runtime_install::installs(&facts);
        // An OpenCodex Desktop install whose own ocx updates headlessly here is offered with the
        // release that updater reports; any other stays the app's.
        let mut desktop_latest: HashMap<String, String> = HashMap::new();
        for install in &mut installs {
            let check = self
                .desktop_headless_check(target, install, login_path.as_deref())
                .await;
            if let Some(latest) = promote_desktop(install, check.as_ref()) {
                desktop_latest.insert(install.row.clone(), latest);
            }
        }
        let link_child = installs.iter().find_map(|i| match &i.kind {
            runtime_install::InstallKind::OpenCodexLinkChild(status)
                if i.row == OPENCODEX_RUNTIME =>
            {
                Some(*status)
            }
            _ => None,
        });
        let role = match (
            link_child,
            installs
                .iter()
                .find(|i| i.row == OPENCODEX_RUNTIME && runs_ocx(i)),
        ) {
            // OpenCodex Remote Link's agent is a Child while attached to a Home's link.
            (Some(status), _) => match status.attached {
                Some(true) => RoleRead::Role(OpenCodexRole::Child),
                Some(false) => RoleRead::Standalone,
                None => RoleRead::Unknown("ocx-child did not say whether it is attached".into()),
            },
            (None, Some(ocx)) => {
                self.opencodex_role(target, ocx, login_path.as_deref())
                    .await
            }
            (None, None) => RoleRead::Unknown("no OpenCodex command to ask".into()),
        };
        let mut snapshots = Vec::new();
        let diagnostic_deadline =
            tokio::time::Instant::now() + Duration::from_secs(8).min(self.command_timeout);
        for install in &installs {
            let current = (!install.version_text.is_empty())
                .then(|| extract_version_token(&install.version_text))
                .flatten();
            self.checked_installs
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(
                    (target.id.clone(), install.row.clone()),
                    (current.clone(), install.identity()),
                );
            snapshots.push(
                self.build_probed_runtime_snapshot(
                    target,
                    install,
                    current,
                    platform,
                    login_path.as_deref(),
                    &desktop_latest,
                    &role,
                    diagnostic_deadline,
                )
                .await,
            );
        }
        Ok(snapshots)
    }

    async fn apply_server_update(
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

    async fn apply_runtime_update(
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
        let held = || fenced.as_ref().map(FencedUpdate::hold);
        let (label, mut out) = if windows {
            // Windows: a native program (node.exe with npm-cli.js, or the CLI's own updater),
            // never a shell (runtime_install_windows).
            let native = crate::service::runtime_install_windows::update_command_with_plan(
                &install,
                &login_path,
                version,
                plan_token.as_deref(),
            )?;
            // npm: the machine's npm lock first, held until the installer ends (#4769). It waits as
            // long as another installer may still be waited for.
            let program = locked_program(&install);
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
                .run_update_child(target, &entry.runtime, Ok(native.command()), wait, hold)
                .await
                .map_err(|e| format!("{} on {} {e}", native.label, where_label(target)))?;
            (native.label, out)
        } else {
            let command = runtime_install::update_command(
                &install,
                &login_path,
                version,
                plan_token.as_deref(),
            )?;
            let wait = budget.installer_wait(self.update_wait)?;
            // npm: run under the machine's npm lock, which the installer process itself holds
            // (#4769). It waits for the lock as long as GOAT waits; an installer that starts later
            // is reported as still running and stays marked as updating until it ends.
            let script = match &fenced {
                Some(fenced) => fenced.around(&command.script)?,
                None => command.script.clone(),
            };
            let script = if uses_npm(&install.kind) {
                under_npm_lock(&script, wait)
            } else if let Some(program) = locked_program(&install) {
                under_cli_lock(&script, program, wait)
            } else {
                script
            };
            let out = self
                .run_update_script(target, &entry.runtime, &script, wait, held())
                .await
                .map_err(|e| format!("{} on {} {e}", command.label, where_label(target)))?;
            (command.label, out)
        };
        // #4748: Claude Code's own settings may hold a proxy that no longer runs.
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
        let after = if windows {
            budget
                .run(
                    "reading the version",
                    crate::service::runtime_install_windows::current_version(&install, &login_path),
                )
                .await
                .and_then(|text| {
                    extract_version_token(&text).ok_or_else(|| "it printed no version".to_owned())
                })
        } else {
            let check = runtime_install::version_command(&install, &login_path);
            let read = async {
                match &fenced {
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
        };
        let after = after.map_err(|why| {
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

    async fn sync_opencodex(
        &self,
        target: &FleetTarget,
        _role: OpenCodexRole,
    ) -> Result<u32, String> {
        // Facts, capabilities and the sync share one budget inside the caller's limit (#4769).
        let budget = Budget::current(HOME_SYNC_DEFAULT);
        let (facts, login_path) = budget
            .run("reading the install", self.runtime_facts(target))
            .await?;
        let Some(ocx) = runtime_install::installs(&facts)
            .into_iter()
            .find(|i| i.row == OPENCODEX_RUNTIME && runs_ocx(i))
        else {
            return Err(format!(
                "OpenCodex is not installed on {}",
                where_label(target)
            ));
        };
        let command = runtime_install::sh_quote(&ocx.command);
        let path = login_path
            .map(|p| format!("PATH={}; export PATH\n", runtime_install::sh_quote(&p)))
            .unwrap_or_default();
        // P1-03.1: an OpenCodex Home's own sync also syncs every connected Child over SSH (its fan-out), with no GOAT
        // fence. GOAT syncs each Child itself over Pen, so a Home that fans out syncs itself alone (GOAT 1
        // OpenCodexSync.ts:225-231).
        let probe =
            format!("{path}{command} capabilities --contracts --json </dev/null 2>/dev/null\n");
        let contracts = budget
            .run(
                "ocx capabilities",
                self.run_runtime_script(target, &probe, self.command_timeout),
            )
            .await
            .map_err(|e| format!("ocx capabilities on {}: {e}", where_label(target)))?;
        let (lines, _work) = (self.lines_for_ocx(target, &ocx.command, path).await)
            .map_err(|e| format!("ocx sync on {}: {e}", where_label(target)))?;
        let script = crate::service::opencodex_child_sync::home_sync_script(
            &lines,
            &command,
            contracts.code,
            &contracts.stdout,
        )
        .map_err(|e| format!("ocx on {}: {e}", where_label(target)))?;
        let out = budget
            .run(
                "ocx sync",
                self.run_unfenced_script(target, &script, self.command_timeout),
            )
            .await
            .map_err(|e| format!("ocx sync on {}: {e}", where_label(target)))?;
        if out.code != Some(0) {
            return Err(format!(
                "ocx sync on {} {}",
                where_label(target),
                out.failure()
            ));
        }
        Ok(parse_opencodex_sync_models_count(&out.stdout))
    }

    async fn latest_server_release(&self) -> Option<String> {
        self.fetch_latest_server_version().await
    }

    fn forget_failed_feeds(&self) {
        LiveFleetBackend::forget_failed_feeds(self);
    }

    async fn start_staged_server_update(&self, interrupt_running: bool) -> Result<(), String> {
        self.start_own_server_update(interrupt_running).await
    }

    async fn local_updates_settled(&self) {
        let step = Duration::from_secs(1);
        let started = tokio::time::Instant::now();
        loop {
            let installing = self
                .running_updates
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .iter()
                .any(|(target, _)| target == "local");
            // While this machine's server updater may still stop this server: until it ended or its
            // fence was revoked, bounded by its deadline and grace (service::updater_fence).
            let server = crate::service::auto_update::server_stop_possible();
            let waited = started.elapsed();
            if !installing && !server {
                return;
            }
            // An installer is never killed (run_update_child); one that hangs this long would otherwise keep
            // this machine from starting any run until GOAT restarts.
            if installing && waited >= INSTALLER_HOLD_MAX {
                tracing::warn!(
                    "an update command still runs after {} min; new runs are admitted again",
                    INSTALLER_HOLD_MAX.as_secs() / 60
                );
                return;
            }
            tokio::time::sleep(step).await;
        }
    }

    async fn local_home_links(&self) -> crate::service::opencodex_home_links::HomeLinksRead {
        self.local_home_links_read().await
    }

    async fn local_home_link_revoke(&self, link_id: &str) -> bool {
        self.local_home_link_revoke_run(link_id).await
    }

    async fn home_link_status(&self, home: &FleetTarget) -> Result<String, String> {
        let (facts, login_path) = self.runtime_facts(home).await?;
        let Some(ocx) = runtime_install::installs(&facts)
            .into_iter()
            .find(|i| i.row == OPENCODEX_RUNTIME && runs_ocx(i))
        else {
            return Err(format!(
                "OpenCodex is not installed on {}",
                where_label(home)
            ));
        };
        let command = runtime_install::sh_quote(&ocx.command);
        let path = login_path
            .map(|p| format!("PATH={}; export PATH\n", runtime_install::sh_quote(&p)))
            .unwrap_or_default();
        let script = format!("{path}{command} link status --json </dev/null 2>/dev/null\n");
        let out = self
            .run_runtime_script(home, &script, self.command_timeout)
            .await
            .map_err(|e| format!("ocx link status on {}: {e}", where_label(home)))?;
        if out.code != Some(0) {
            return Err(format!(
                "ocx link status on {} {}",
                where_label(home),
                out.failure()
            ));
        }
        Ok(out.stdout)
    }

    async fn start_bound_child_sync(
        &self,
        link_id: &str,
    ) -> Result<
        tokio::sync::oneshot::Receiver<Result<BoundSyncEnd, String>>,
        OpenCodexChildSyncOutcome,
    > {
        let failed = |error: String| OpenCodexChildSyncOutcome::Failed {
            error: crate::service::opencodex_child_sync::one_line(&error),
        };
        if !crate::service::opencodex_child_sync::valid_link_id(link_id) {
            return Err(failed("not an OpenCodex link id".to_owned()));
        }
        let this = FleetTarget {
            id: "local".to_owned(),
            host: "local".to_owned(),
            machine_label: self.local_host_label.clone(),
            is_local: true,
            platform: "unknown".to_owned(),
            aliases: Vec::new(),
        };
        let (facts, login_path) = self.runtime_facts(&this).await.map_err(failed)?;
        let Some(ocx) = runtime_install::installs(&facts)
            .into_iter()
            .find(|i| i.row == OPENCODEX_RUNTIME && runs_ocx(i))
        else {
            return Err(failed(
                "OpenCodex is not installed on this machine".to_owned(),
            ));
        };
        // An older ocx would not bind the sync to the link: never run it unbound.
        if !crate::service::opencodex_child_sync::supports_expect_link(&ocx.version_text) {
            return Err(OpenCodexChildSyncOutcome::Deferred {
                reason: goat2_contracts::OpenCodexSyncDeferralKnown::OpencodexTooOld.into(),
                busy_threads: None,
            });
        }
        let command = runtime_install::sh_quote(&ocx.command);
        let path = login_path
            .map(|p| format!("PATH={}; export PATH\n", runtime_install::sh_quote(&p)))
            .unwrap_or_default();
        let (lines, work) =
            (self.lines_for_ocx(&this, &ocx.command, path).await).map_err(failed)?;
        let script =
            format!("{lines}exec {command} sync --json --expect-link {link_id} </dev/null\n");
        let mut cmd = (self.unfenced_command(&this, &script).await).map_err(failed)?;
        // Never stopped: a sync stopped midway can leave the link half applied.
        cmd.kill_on_drop(false);
        let child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
            .map_err(|e| failed(format!("could not start ocx sync: {e}")))?;
        let (done, result) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let _work = work;
            let end = match child.wait_with_output().await {
                Ok(output) => {
                    let out = ScriptOutput::from(output);
                    Ok(BoundSyncEnd {
                        failure: out.failure(),
                        code: out.code,
                        stdout: out.stdout,
                        stderr: out.stderr,
                    })
                }
                Err(err) => Err(format!("could not wait for ocx sync: {err}")),
            };
            let _ = done.send(end);
        });
        Ok(result)
    }
}

/// Resolves the local `DesktopApp` probe snapshot when this host is app-owned (`HostOwner::App`)
/// with an installed bundle on disk, or when `GOAT_DESKTOP_APP_VERSION` is explicitly injected.
/// Headless `HostOwner::Service` hosts ignore `desktop_app_path` so an unopened `.app` bundle on
/// disk never emits a ghost DesktopApp row.
pub(super) async fn resolve_local_desktop_snapshot(
    host_owner: crate::config::HostOwner,
    desktop_app_path: Option<&std::path::Path>,
    env_desktop_version: Option<String>,
    platform: &str,
) -> Option<ServerProbeSnapshot> {
    let env_version = env_desktop_version
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty());
    let installed_app = if host_owner == crate::config::HostOwner::App {
        match desktop_app_path {
            Some(app) if tokio::fs::try_exists(app).await.unwrap_or(false) => Some(app),
            _ => None,
        }
    } else {
        None
    };
    let desktop_version = match (env_version, installed_app) {
        (None, Some(app)) => tokio::fs::read_to_string(app.join("Contents/Info.plist"))
            .await
            .ok()
            .and_then(|p| goat2_fleet::desktop_app::plist_short_version(&p)),
        (v, _) => v,
    };
    if desktop_version.is_some() || installed_app.is_some() {
        Some(ServerProbeSnapshot {
            kind: FleetServerKind::DesktopApp,
            platform: platform.to_owned(),
            current_version: desktop_version,
            available_version: None,
            selectable: false,
            reason: Some("managed by desktop app updater".to_string()),
        })
    } else {
        None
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

#[cfg(test)]
mod budget_tests {
    #[test]
    fn a_remote_update_fits_inside_the_apply_timeout() {
        let cfg = super::remote_update_prepare_config();
        let apply = super::super::FleetUpdaterConfig::default().apply_timeout;
        let worst = cfg.worst_case_release_upgrade();
        assert!(worst < apply, "{worst:?} >= {apply:?}");
    }
}
