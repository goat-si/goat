//! The checked in-place update, its rollback and the job execution steps.

use super::*;

#[allow(clippy::too_many_arguments)] // discipline-allow: suppression-reason update_with plus the planned old version (#4765)
pub(super) fn update_checked(
    runner: &dyn LaunchdRunner,
    dir: &Path,
    agent_dir: &Path,
    prefix: &Path,
    exe: &Path,
    version: &str,
    uid: u32,
    expected_old: Option<&str>,
) -> Result<Value, String> {
    let new_exe = managed_exe(prefix, exe, Some(version))?;
    let new_dir = new_exe
        .parent()
        .ok_or("managed executable has no version folder")?
        .to_path_buf();
    let label = service::label(dir);
    // The service runs from <prefix>/current/<label>/goat2-host so macOS TCC grants survive
    // updates (stable_install.rs).
    let layout = stable_install::Layout::new(prefix, &label)?;
    let ctx = Context {
        runner,
        dir,
        plist: agent_dir.join(format!("{label}.plist")),
        label,
        domain: format!("gui/{uid}"),
        deadline: Instant::now() + Duration::from_secs(180),
        macos_major: std::cell::OnceCell::new(),
    };
    let _lock = service::lock_unit(
        &agent_dir.join(format!(".{}.goat2.lock", ctx.label)),
        ctx.deadline,
    )?;
    let old = ctx
        .snapshot()?
        .ok_or("service is not installed; update will not install it")?;
    let old_stable = old.spec.exe == layout.exe();
    let old_exe = if old_stable {
        let canonical = std::fs::canonicalize(&old.spec.exe)
            .map_err(|e| format!("canonicalize installed executable: {e}"))?;
        if !std::fs::metadata(&canonical).is_ok_and(|m| m.is_file()) {
            return Err("installed stable executable is not a file".into());
        }
        canonical
    } else {
        managed_exe(prefix, &old.spec.exe, None)?
    };
    if old_exe != old.spec.exe {
        return Err("installed executable path is not canonical; refusing update".into());
    }
    let job = ctx.loaded(Some(&old))?;
    let pid = match &job {
        Some(job) if job.state == "running" && job.pid.is_some() => job.pid,
        Some(job) if job.state == "not running" && job.pid.is_none() => None,
        None => None,
        _ => return Err("ambiguous launchd service state; refusing update".into()),
    };
    let host = runner.host_status(dir, ctx.remaining()?.min(Duration::from_secs(2)));
    if let Some(pid) = pid {
        if host["running"] != true
            || host["owner"] != "service"
            || host["pid"].as_u64() != Some(u64::from(pid))
            || host["dataDir"].as_str() != dir.to_str()
        {
            return Err("running host does not match the loaded service; refusing update".into());
        }
    } else {
        if host["running"] != false {
            return Err("host status is not idle; refusing update".into());
        }
        runner.ensure_host_absent(dir)?;
    }
    let old_version = if pid.is_some() {
        Some(
            host["version"]
                .as_str()
                .filter(|v| !v.is_empty())
                .ok_or("running service has no version; refusing update")?
                .to_owned(),
        )
    } else if old_stable {
        Some(
            layout
                .version()?
                .ok_or("installed stable copy has no version; refusing update")?,
        )
    } else {
        Some(
            old_exe
                .parent()
                .and_then(Path::file_name)
                .and_then(|v| v.to_str())
                .ok_or("installed version is not UTF-8")?
                .to_owned(),
        )
    };
    if let Some(expected) = expected_old
        && old_version.as_deref() != Some(expected)
    {
        return Err(format!(
            "the service now runs {}, not {expected} as planned; refusing update",
            old_version.as_deref().unwrap_or("an unknown version")
        ));
    }
    let spec = Spec {
        exe: layout.exe(),
        data_dir: old.spec.data_dir.clone(),
        port: old.spec.port,
        path_env: old.spec.path_env.clone(),
    };
    let body = service::render_plist(&spec)?;
    // Copy the new version beside the stable folder while the old one still runs.
    let mut staged = Some(layout.prepare(&new_dir, version)?);
    let mut warnings: Vec<String> = staged
        .as_ref()
        .and_then(stable_install::Staged::note)
        .map(str::to_owned)
        .into_iter()
        .collect();
    let mut activation: Option<stable_install::Activation> = None;
    if !ctx.unchanged(&old) || ctx.loaded(Some(&old))? != job {
        return Err("service changed before update; refusing stop".into());
    }
    ctx.safe_host_record()?;
    if pid.is_none() {
        runner.ensure_host_absent(dir)?;
    }
    let mut stop_failed = false;
    let update_result = (|| {
        if job.is_some()
            && let Err(error) = ctx.bootout(pid)
        {
            stop_failed = true;
            return Err(error);
        }
        if !ctx.unchanged(&old) || ctx.loaded(Some(&old))?.is_some() {
            return Err("service changed after stop; refusing replacement".into());
        }
        let after_stop = runner.host_status(dir, ctx.remaining()?.min(Duration::from_secs(2)));
        if after_stop["running"] != false {
            return Err("a host is running after service stop; refusing replacement".into());
        }
        runner.ensure_host_absent(dir)?;
        activation = Some(
            staged
                .take()
                .ok_or("stable copy was already used")?
                .activate()?,
        );
        let tmp = ctx.temp(body.as_bytes())?;
        ctx.replace(&tmp, Some(&old))?;
        runner.ensure_host_absent(dir)?;
        ctx.bootstrap()?;
        ctx.mutate("kickstart")?;
        let report = ctx.verify_running(pid.map(u64::from))?;
        if report["server"]["version"].as_str() != Some(version) {
            return Err(format!(
                "updated service reports unexpected version: {report}"
            ));
        }
        Ok(report)
    })();
    let Err(update_error) = update_result else {
        let mut report = update_result?;
        if let Some(activation) = activation.take()
            && let Err(error) = activation.commit()
        {
            warnings.push(format!(
                "updated, but the replaced copy was not moved to {} (the next update keeps it there): {error}",
                layout.previous().display()
            ));
        }
        if !warnings.is_empty() {
            report["warnings"] = json!(warnings);
        }
        return Ok(report);
    };
    let old_version = old_version.expect("old version was established before stopping");
    // Recovery gets its own deadline, but retains the same unit lock.
    let recovery = Context {
        deadline: Instant::now() + Duration::from_secs(180),
        ..ctx
    };
    if stop_failed
        && recovery.unchanged(&old)
        && let Ok(Some(current_job)) = recovery.loaded(Some(&old))
    {
        let host = recovery.runner.host_status(dir, Duration::from_secs(2));
        if Some(&current_job) == job.as_ref()
            && pid.is_some()
            && host["running"] == true
            && host["owner"] == "service"
            && host["pid"].as_u64() == pid.map(u64::from)
            && host["dataDir"].as_str() == dir.to_str()
            && host["version"].as_str() == Some(&old_version)
            && recovery.remaining().and_then(|remaining| {
                recovery.runner.service_stopping(
                    dir,
                    pid.expect("checked above"),
                    remaining.min(Duration::from_secs(2)),
                )
            }) == Ok(false)
        {
            // A bootout whose client timed out can still be carried out after this probe (S9c
            // final review P1): nothing was replaced, but never call it a clean abort.
            let dir_arg = dir.display();
            return Err(format!(
                "update failed: {update_error}; old service still answered unchanged and nothing was replaced, but the stop may still be pending; if 'goat2-host service status --data-dir {dir_arg}' then shows it stopped, run: goat2-host service restart --data-dir {dir_arg}"
            ));
        }
    }
    let mut restore_files = || match activation.take() {
        Some(activation) => activation.revert(),
        None => Ok(()),
    };
    let recovery_result = if stop_failed {
        (|| {
            if !recovery.unchanged(&old) {
                return Err("service definition changed after uncertain stop".into());
            }
            if let Some(pid) = pid {
                recovery
                    .runner
                    .wait_for_exit(pid, recovery.remaining()?.min(Duration::from_secs(10)))?;
            }
            let job = recovery.loaded(Some(&old))?;
            if !match &job {
                None => true,
                Some(job) => job.state == "not running" && job.pid.is_none(),
            } {
                return Err("service state is uncertain after stop".into());
            }
            if recovery
                .runner
                .host_status(dir, recovery.remaining()?.min(Duration::from_secs(2)))["running"]
                != false
            {
                return Err("host state is uncertain after stop".into());
            }
            recovery.runner.ensure_host_absent(dir)?;
            rollback(
                &recovery,
                &old,
                body.as_bytes(),
                pid,
                &old_version,
                &mut restore_files,
            )
        })()
    } else {
        rollback(
            &recovery,
            &old,
            body.as_bytes(),
            pid,
            &old_version,
            &mut restore_files,
        )
    };
    let kept = activation.as_ref().map_or_else(String::new, |a| {
        format!(
            "; the replaced version's files are kept at {}",
            a.aside().display()
        )
    });
    let noted: String = warnings.iter().map(|w| format!("; {w}")).collect();
    match recovery_result {
        Ok(()) => Err(format!(
            "update failed: {update_error}; rolled back to {old_version}{noted}"
        )),
        Err(rollback_error) => {
            let backup = recovery.temp(&old.bytes);
            let dir_arg = shell_quote(&dir.to_string_lossy());
            let target = shell_quote(&recovery.target());
            let plist = shell_quote(&recovery.plist.to_string_lossy());
            let inspect =
                format!("launchctl print {target}; goat2-host service status --data-dir {dir_arg}");
            let recovery_instructions = match backup {
                Ok(backup) => {
                    let restore = format!(
                        "launchctl bootout {target}; cp {} {plist}",
                        shell_quote(&backup.to_string_lossy())
                    );
                    let start = if pid.is_some() {
                        format!(
                            "; launchctl bootstrap {} {plist}; goat2-host service restart --data-dir {dir_arg}",
                            shell_quote(&recovery.domain)
                        )
                    } else {
                        format!("; to start later: goat2-host service restart --data-dir {dir_arg}")
                    };
                    format!(
                        "original plist saved at {}; after inspecting and confirming no foreign host is running, recovery commands: {inspect}; {restore}; goat2-host service status --data-dir {dir_arg}{start}",
                        backup.display()
                    )
                }
                Err(e) => format!(
                    "could not save original plist for manual recovery: {e}; original executable: {}; inspect with: {inspect}; goat2-host service restart --data-dir {dir_arg}",
                    old.spec.exe.display()
                ),
            };
            Err(format!(
                "update failed: {update_error}; rollback failed: {rollback_error}; {recovery_instructions}{kept}{noted}"
            ))
        }
    }
}

pub(super) fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub(super) fn rollback(
    ctx: &Context<'_>,
    old: &Snapshot,
    new_bytes: &[u8],
    previous_pid: Option<u32>,
    old_version: &str,
    restore_files: &mut dyn FnMut() -> Result<(), String>,
) -> Result<(), String> {
    let current = ctx.snapshot()?.ok_or("plist disappeared during update")?;
    if current.bytes != old.bytes && current.bytes != new_bytes {
        return Err("plist changed during update; refusing rollback".into());
    }
    let job = ctx.loaded(Some(&current))?;
    let host = ctx
        .runner
        .host_status(ctx.dir, ctx.remaining()?.min(Duration::from_secs(2)));
    match &job {
        Some(job) if job.state == "running" && job.pid.is_some() => {
            if host["running"] != true
                || host["owner"] != "service"
                || host["pid"].as_u64() != job.pid.map(u64::from)
                || host["dataDir"].as_str() != ctx.dir.to_str()
            {
                return Err(
                    "running host does not match loaded service; refusing rollback stop".into(),
                );
            }
        }
        Some(job) if job.state == "not running" && job.pid.is_none() => {
            if host["running"] != false {
                return Err("host status is not idle; refusing rollback".into());
            }
            ctx.runner.ensure_host_absent(ctx.dir)?;
        }
        None => {
            if host["running"] != false {
                return Err("host status is not idle; refusing rollback".into());
            }
            ctx.runner.ensure_host_absent(ctx.dir)?;
        }
        _ => return Err("ambiguous job state; refusing rollback".into()),
    }
    if job.is_some() {
        ctx.mutate("bootout")?;
    }
    if !ctx.unchanged(&current) || ctx.loaded(Some(&current))?.is_some() {
        return Err("service changed during rollback stop".into());
    }
    if ctx
        .runner
        .host_status(ctx.dir, ctx.remaining()?.min(Duration::from_secs(2)))["running"]
        != false
    {
        return Err("host is running after rollback stop".into());
    }
    ctx.runner.ensure_host_absent(ctx.dir)?;
    // Put the old version's files back at the stable path before its definition returns.
    restore_files()?;
    if current.bytes != old.bytes {
        let tmp = ctx.temp(&old.bytes)?;
        ctx.replace(&tmp, Some(&current))?;
    }
    let Some(previous_pid) = previous_pid else {
        return Ok(());
    };
    ctx.bootstrap()?;
    ctx.mutate("kickstart")?;
    let report = ctx.verify_running(Some(u64::from(previous_pid)))?;
    if report["server"]["version"].as_str() != Some(old_version) {
        return Err(format!(
            "restored service reports unexpected version: {report}"
        ));
    }
    Ok(())
}
pub(super) fn execute(
    runner: &dyn LaunchdRunner,
    command: ServiceCommand,
    dir: &Path,
    agent_dir: &Path,
    exe: &Path,
    path: &str,
    uid: u32,
) -> Result<Value, String> {
    let label = service::label(dir);
    let ctx = Context {
        runner,
        dir,
        plist: agent_dir.join(format!("{label}.plist")),
        label,
        domain: format!("gui/{uid}"),
        deadline: Instant::now() + Duration::from_secs(180),
        macos_major: std::cell::OnceCell::new(),
    };
    std::fs::create_dir_all(agent_dir).map_err(|e| e.to_string())?;
    let _lock = service::lock_unit(
        &agent_dir.join(format!(".{}.goat2.lock", ctx.label)),
        ctx.deadline,
    )?;
    match command {
        ServiceCommand::Status => ctx.report(),
        ServiceCommand::Install {
            no_start,
            allow_dev_binary,
        } => {
            if !allow_dev_binary && systemd::bad_binary(exe) {
                return Err("refusing binary under a temporary or cargo target directory; use --allow-dev-binary".into());
            }
            if exe.file_name().and_then(|n| n.to_str()) != Some("goat2-host") {
                return Err("executable must be named goat2-host".into());
            }
            // A managed install registers its stable copy (stable_install.rs), so TCC grants
            // given to the service keep applying after updates. Any other binary (a dev build,
            // an app bundle's) is registered where it is.
            let (registered, mut staged) = match stable_install::managed_source(exe) {
                Some(source) => {
                    let layout = stable_install::Layout::new(&source.prefix, &ctx.label)?;
                    // Reuse the stable copy only when its goat2-host is this version's.
                    let staged = if source.dir == layout.dir()
                        || layout.holds(&source.dir, &source.version)
                    {
                        None
                    } else {
                        Some(layout.prepare(&source.dir, &source.version)?)
                    };
                    (layout.exe(), staged)
                }
                None => (exe.to_path_buf(), None),
            };
            let mut spec = Spec {
                exe: registered,
                data_dir: dir.into(),
                port: 0,
                path_env: path.into(),
            };
            let old = ctx.snapshot()?;
            let job = ctx.loaded(old.as_ref())?;
            if no_start && job.is_some() {
                // The loaded job keeps running as it is: never swap its executable under it,
                // and keep its saved PATH and port, so only the plist's schema converges
                // (applied at its next load). The caller's shell PATH is not the service's.
                if staged.is_some() || old.as_ref().is_some_and(|s| s.spec.exe != spec.exe) {
                    return Err(
                        "loaded service would change; refusing --no-start replacement".into(),
                    );
                }
                if let Some(old) = &old {
                    spec.path_env.clone_from(&old.spec.path_env);
                    spec.port = old.spec.port;
                }
            }
            let body = service::render_plist(&spec)?;
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            if !no_start && job.is_some() {
                ctx.mutate("bootout")?;
            }
            if old.as_ref().is_some_and(|s| !ctx.unchanged(s)) {
                return Err("plist changed before replacement".into());
            }
            if let Some(staged) = staged.take() {
                staged.activate()?.commit()?;
            }
            let tmp = ctx.temp(body.as_bytes())?;
            ctx.replace(&tmp, old.as_ref())?;
            if no_start {
                return ctx.report();
            }
            ctx.bootstrap()?;
            ctx.mutate("kickstart")?;
            ctx.verify_running(None)
        }
        ServiceCommand::Restart => {
            let (_, job) = ctx.checked_job()?;
            let previous = job.as_ref().and_then(|j| j.pid).map(u64::from);
            if job.is_none() {
                ctx.bootstrap()?;
                ctx.mutate("kickstart")?;
            } else {
                ctx.mutate("restart")?;
            }
            ctx.verify_running(previous)
        }
        ServiceCommand::Uninstall => {
            let Some(original) = ctx.snapshot()? else {
                ctx.loaded(None)?;
                return Ok(json!({"installed":false,"running":false}));
            };
            if ctx.loaded(Some(&original))?.is_some() {
                ctx.mutate("bootout")?;
            }
            if !ctx.unchanged(&original) {
                return Err("plist changed before removal".into());
            }
            ctx.remove(&original)?;
            Ok(json!({"installed":false,"running":false}))
        }
    }
}
