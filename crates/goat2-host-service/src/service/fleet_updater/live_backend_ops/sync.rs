use super::super::*;

fn find_ocx_install(
    facts: &runtime_install::ProbeFacts,
    missing_error: String,
) -> Result<runtime_install::RuntimeInstall, String> {
    let ocx = runtime_install::installs(facts)
        .into_iter()
        .find(|i| i.row == OPENCODEX_RUNTIME && runs_ocx(i))
        .ok_or(missing_error)?;
    match ocx.no_version {
        runtime_install::NoVersion::Held => Err(format!(
            "GOAT did not start OpenCodex. {}",
            goat2_engine_api::macos_asks::MACOS_ASKS
        )),
        other if other.is_silent() => Err("OpenCodex gave no answer".to_owned()),
        _ => Ok(ocx),
    }
}

fn ocx_shell_command_and_path(
    ocx: &runtime_install::RuntimeInstall,
    login_path: Option<String>,
) -> (String, String) {
    let command = runtime_install::sh_quote(&ocx.command);
    let path = login_path
        .map(|p| format!("PATH={}; export PATH\n", runtime_install::sh_quote(&p)))
        .unwrap_or_default();
    (command, path)
}

impl LiveFleetBackend {
    pub(super) async fn sync_opencodex_impl(
        &self,
        target: &FleetTarget,
        _role: OpenCodexRole,
    ) -> Result<u32, String> {
        // Facts, capabilities and the sync share one budget inside the caller's limit (#4769).
        let budget = Budget::current(HOME_SYNC_DEFAULT);
        let (facts, login_path) = budget
            .run("reading the install", self.runtime_facts(target))
            .await?;
        let ocx = find_ocx_install(
            &facts,
            format!("OpenCodex is not installed on {}", where_label(target)),
        )?;
        let (command, path) = ocx_shell_command_and_path(&ocx, login_path);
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

    pub(super) async fn home_link_status_impl(&self, home: &FleetTarget) -> Result<String, String> {
        let (facts, login_path) = self.runtime_facts(home).await?;
        let ocx = find_ocx_install(
            &facts,
            format!("OpenCodex is not installed on {}", where_label(home)),
        )?;
        let (command, path) = ocx_shell_command_and_path(&ocx, login_path);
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

    pub(super) async fn start_bound_child_sync_impl(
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
        let ocx = find_ocx_install(
            &facts,
            "OpenCodex is not installed on this machine".to_owned(),
        )
        .map_err(failed)?;
        // An older ocx would not bind the sync to the link: never run it unbound.
        if !crate::service::opencodex_child_sync::supports_expect_link(&ocx.version_text) {
            return Err(OpenCodexChildSyncOutcome::Deferred {
                reason: goat2_contracts::OpenCodexSyncDeferralKnown::OpencodexTooOld.into(),
                busy_threads: None,
            });
        }
        let (command, path) = ocx_shell_command_and_path(&ocx, login_path);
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
