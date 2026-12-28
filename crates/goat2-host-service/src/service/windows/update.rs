//! Managed executable checks, update status and the in-place update with recovery.

use super::*;

/// The managed executable `exe` names, canonical and in its plain Win32 form
/// ([task::plain_windows_path]): `std::fs::canonicalize` answers `\\?\C:\...` while a task's
/// command (written by this host, the installer or a person) is plain, so callers compare against
/// the plain form of the path they hold. DESKTOP-7ITA50E refused every update with "installed
/// executable path is not canonical" because the verbatim answer never equalled the task's command.
pub(super) fn managed_exe(
    prefix: &Path,
    exe: &Path,
    version: Option<&str>,
) -> Result<PathBuf, String> {
    let root = std::fs::canonicalize(prefix).map_err(|e| format!("canonicalize prefix: {e}"))?;
    let path = std::fs::canonicalize(exe).map_err(|e| format!("canonicalize executable: {e}"))?;
    let relative = path
        .strip_prefix(root.join("versions"))
        .map_err(|_| "executable is outside managed versions")?;
    let parts: Vec<_> = relative.components().collect();
    let [
        std::path::Component::Normal(installed),
        std::path::Component::Normal(name),
    ] = parts.as_slice()
    else {
        return Err("executable is not in a managed version directory".into());
    };
    if *name != std::ffi::OsStr::new("goat2-host.exe")
        || version.is_some_and(|v| *installed != std::ffi::OsStr::new(v))
        || !std::fs::metadata(&path)
            .map_err(|e| e.to_string())?
            .is_file()
    {
        return Err("executable name or version does not match managed installation".into());
    }
    Ok(task::plain_windows_path(&path))
}

/// Update an existing service to a staged executable within its managed prefix.
pub fn update(
    dir: &Path,
    prefix: &Path,
    exe: &Path,
    version: &str,
) -> Result<Value, (i32, String)> {
    let runner = task::ProcessRunner;
    let adopted = crate::service::windows_data_dir::adopt(&runner, dir).map_err(|e| (1, e))?;
    let (account, sid) = identity(&runner).map_err(|e| (1, e))?;
    update_with(&runner, &adopted, prefix, exe, version, &account, &sid).map_err(|e| (1, e))
}

/// Inspect an installed task from any version under this managed prefix.
pub fn status_for_update(dir: &Path, prefix: &Path) -> Result<Value, (i32, String)> {
    let runner = task::ProcessRunner;
    let adopted = crate::service::windows_data_dir::adopt(&runner, dir).map_err(|e| (1, e))?;
    let (account, sid) = identity(&runner).map_err(|e| (1, e))?;
    status_for_update_with(&runner, &adopted, prefix, &account, &sid).map_err(|e| (1, e))
}

pub(super) fn status_for_update_with(
    runner: &dyn Manager,
    registration: &crate::service::windows_data_dir::Registration,
    prefix: &Path,
    account: &str,
    sid: &str,
) -> Result<Value, String> {
    let dir = registration.dir.as_path();
    let stable = Stable::for_unit(&canonical_prefix(prefix)?, &registration.unit);
    let mut ctx = Context {
        runner,
        dir,
        spec: Spec {
            exe: stable.exe.clone(),
            data_dir: dir.into(),
            port: 0,
            path_env: String::new(),
        },
        binary: PathBuf::new(),
        stable: Some(stable),
        source: None,
        name: registration.name(),
        account: account.into(),
        sid: sid.into(),
        deadline: Instant::now() + Duration::from_secs(60),
    };
    let Some(xml) = ctx.xml()? else {
        // No task runs the server, but one started another way may still run: an update restarts it only
        // when it is named here, as systemd and launchd do.
        let server = runner.host_status(dir, Duration::from_secs(2));
        return Ok(json!({"installed": false, "running": false, "server": server}));
    };
    let exe = ctx.owned_command(&xml)?;
    let version_exe = ctx.resolve(&exe)?;
    ctx.spec.exe = exe.clone();
    let mut report = ctx.report()?;
    if report["running"] == true {
        let pid = report["mainPid"]
            .as_u64()
            .and_then(|p| u32::try_from(p).ok())
            .ok_or("invalid task pid")?;
        let loaded =
            runner.process_executable(pid, ctx.remaining()?.min(Duration::from_secs(10)))?;
        if ctx.resolve(&loaded)? != version_exe || ctx.pid()? != Some(pid) {
            return Err("running task executable or pid does not match registration".into());
        }
    }
    if ctx.xml()?.as_deref() != Some(xml.as_str()) || ctx.resolve(&exe)? != version_exe {
        return Err("task definition changed during status inspection".into());
    }
    report["registeredExe"] = json!(exe);
    // The version folder the task starts (through the stable path's junction when it has one).
    report["versionExe"] = json!(version_exe);
    Ok(report)
}

/// The install prefix, canonical in its plain Win32 form (the form task commands use).
pub(super) fn canonical_prefix(prefix: &Path) -> Result<PathBuf, String> {
    std::fs::canonicalize(prefix)
        .map(|p| task::plain_windows_path(&p))
        .map_err(|e| format!("canonicalize prefix: {e}"))
}

pub(super) fn recovery_commands(
    dir: &Path,
    name: &str,
    old_xml: &str,
    start: bool,
    old_binary: Option<&Path>,
) -> String {
    let encoded =
        base64::engine::general_purpose::STANDARD.encode(crate::service::task_xml_utf16(old_xml));
    let path = dir
        .join("goat2-recovery-task.xml")
        .to_string_lossy()
        .replace('\'', "''");
    let data_dir = dir.to_string_lossy().replace('\'', "''");
    let name = name.replace('\'', "''");
    let start_command = if start {
        format!("\nschtasks.exe /Run /TN '{name}'")
    } else {
        String::new()
    };
    // A task on the stable path is never rewritten by an update: it starts whatever its junction
    // points at, and the old build points it back (leaving the unchanged task alone).
    let restore = match old_binary {
        Some(old) => format!(
            "& '{}' service install --no-start --data-dir '{data_dir}'",
            old.to_string_lossy().replace('\'', "''")
        ),
        None => format!(
            "[IO.File]::WriteAllBytes('{path}', [Convert]::FromBase64String('{encoded}'))\nschtasks.exe /Create /TN '{name}' /XML '{path}' /F"
        ),
    };
    format!(
        "Inspect in PowerShell:\ngoat2-host service status --data-dir '{data_dir}'\nschtasks.exe /Query /TN '{name}' /V\nAfter independently confirming the task is owned and no host or task instance is running, recover in PowerShell:\n{restore}{start_command}"
    )
}

pub(super) fn update_with(
    runner: &dyn Manager,
    registration: &crate::service::windows_data_dir::Registration,
    prefix: &Path,
    exe: &Path,
    version: &str,
    account: &str,
    sid: &str,
) -> Result<Value, String> {
    let new_exe = managed_exe(prefix, exe, Some(version))?;
    let new_dir = new_exe
        .parent()
        .ok_or("managed executable has no version folder")?
        .to_path_buf();
    let dir = registration.dir.as_path();
    let stable = Stable::for_unit(&canonical_prefix(prefix)?, &registration.unit);
    let deadline = Instant::now() + Duration::from_secs(180);
    let _lock = crate::service::lock_unit(&dir.join(".goat2-service.lock"), deadline)?;
    let mut ctx = Context {
        runner,
        dir,
        name: registration.name(),
        spec: Spec {
            exe: stable.exe.clone(),
            data_dir: dir.into(),
            port: 0,
            path_env: String::new(),
        },
        binary: new_exe.clone(),
        stable: Some(stable.clone()),
        source: None,
        account: account.into(),
        sid: sid.into(),
        deadline,
    };
    let old_xml = ctx
        .xml()?
        .ok_or("service is not installed; update will not install it")?;
    // The task starts the stable path (switched by repointing its junction) or, registered before
    // the stable path existed, a version folder of this install (moved to the stable path once).
    let old_command = ctx.owned_command(&old_xml)?;
    let old_stable = old_command == stable.exe;
    let link_before = ctx.owned_link(&stable)?;
    let old_exe = ctx.resolve(&old_command)?;
    let old_installed_version = old_exe
        .parent()
        .and_then(Path::file_name)
        .and_then(|v| v.to_str())
        .filter(|v| !v.is_empty())
        .ok_or("installed version is not UTF-8")?
        .to_owned();
    let new_spec = ctx.spec.clone();
    ctx.spec.exe = old_command.clone();
    let old_spec = ctx.spec.clone();
    let recovery_binary = old_stable.then_some(old_exe.as_path());
    let report = ctx.report()?;
    let old_version = report["server"]["version"]
        .as_str()
        .filter(|v| !v.is_empty())
        .map(str::to_owned);
    let pid = if report["running"] == true {
        if old_version.is_none() {
            return Err("running service has no verifiable version; refusing update".into());
        }
        let pid = report["mainPid"]
            .as_u64()
            .and_then(|p| u32::try_from(p).ok())
            .filter(|p| *p != 0)
            .ok_or("invalid task pid")?;
        if ctx.xml()?.as_deref() != Some(&old_xml) || ctx.pid()? != Some(pid) {
            return Err("service changed before update; refusing stop".into());
        }
        if let Err(error) = ctx.stop_expected(Some(pid)) {
            // A failed request may have stopped the host despite losing its response.
            // Keep the lock and inspect with a fresh budget before taking any action.
            ctx.deadline = Instant::now() + Duration::from_secs(180);
            let inspection = (|| -> Result<bool, String> {
                let until = Instant::now() + runner.stop_timeout().min(ctx.remaining()?);
                // Only an authenticated response from the original instance can prove
                // that it is not already committed to stopping.
                let not_stopping = matches!(
                    runner.host_stopping(
                        dir,
                        pid,
                        until
                            .saturating_duration_since(Instant::now())
                            .min(Duration::from_secs(2))
                    ),
                    Ok(false)
                );
                loop {
                    if ctx.xml()?.as_deref() != Some(old_xml.as_str()) {
                        return Err("original task definition changed or disappeared".into());
                    }
                    let current_pid = ctx.pid_before(until)?;
                    if not_stopping && current_pid == Some(pid) {
                        let report = ctx.report()?;
                        if report["running"] == true
                            && current_pid == Some(pid)
                            && report["mainPid"].as_u64() == Some(pid.into())
                            && report["server"]["version"].as_str() == old_version.as_deref()
                        {
                            let loaded = runner.process_executable(
                                pid,
                                ctx.remaining()?.min(Duration::from_secs(10)),
                            )?;
                            if ctx.resolve(&loaded)? != old_exe
                                || ctx.pid()? != Some(pid)
                                || ctx.xml()?.as_deref() != Some(old_xml.as_str())
                            {
                                return Err("old service changed during inspection".into());
                            }
                            return Ok(false);
                        }
                    }
                    if current_pid.is_some() && current_pid != Some(pid) {
                        return Err("task process changed during stop inspection".into());
                    }
                    if current_pid.is_none()
                        && runner.process_exited(
                            pid,
                            until
                                .saturating_duration_since(Instant::now())
                                .min(Duration::from_secs(10)),
                        )?
                    {
                        ctx.ensure_stopped()?;
                        runner.ensure_host_absent(dir)?;
                        if ctx.xml()?.as_deref() != Some(old_xml.as_str()) {
                            return Err("original task definition changed during inspection".into());
                        }
                        return Ok(true);
                    }
                    let remaining = until.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err("old process or task has not verifiably exited before the inspection deadline".into());
                    }
                    runner.wait_for_stop_poll(Duration::from_millis(200).min(remaining));
                }
            })();
            match inspection {
                Ok(true) => {}
                Ok(false) => {
                    // A stop that may have been delivered can still be processed after this probe
                    // (S9c final review P1): nothing was replaced, but never call it a clean abort.
                    return Err(format!(
                        "service stop failed: {error}; original service still answered and nothing was replaced, but the stop may still be pending; if 'goat2-host service status' then shows it stopped: {}",
                        recovery_commands(dir, &ctx.name, &old_xml, true, recovery_binary)
                    ));
                }
                Err(inspect_error) => {
                    return Err(format!(
                        "service stop failed: {error}; stop outcome is uncertain: {inspect_error}. {}",
                        recovery_commands(dir, &ctx.name, &old_xml, true, recovery_binary)
                    ));
                }
            }
        }
        Some(pid)
    } else {
        if report["server"]["running"] != false {
            return Err(
                "running host does not match the scheduled service; refusing update".into(),
            );
        }
        ctx.ensure_stopped()?;
        runner.ensure_host_absent(dir)?;
        None
    };
    let mut registered_xml: Option<String> = None;
    let mut pointed = false;
    let result = (|| -> Result<Value, String> {
        if ctx.xml()?.as_deref() != Some(&old_xml) {
            return Err("service changed after stop; refusing replacement".into());
        }
        ctx.ensure_stopped()?;
        if runner.host_status(dir, ctx.remaining()?.min(Duration::from_secs(2)))["running"] != false
        {
            return Err("a host is running after service stop; refusing replacement".into());
        }
        runner.ensure_host_absent(dir)?;
        if runner.junction_target(&stable.link)? != link_before {
            return Err("the stable path changed during the update; refusing replacement".into());
        }
        if old_stable {
            // The task already starts the stable path: point it at the new version. The task
            // definition is not touched, so a standard token completes the update.
            runner.point_junction(&stable.link, &new_dir)?;
            pointed = true;
            if ctx.xml()?.as_deref() != Some(&old_xml) {
                return Err("service changed during the version switch".into());
            }
            ctx.spec = new_spec.clone();
        } else {
            // Once: move a versioned task to the stable path, pointed at the new version.
            let xml = crate::service::render_named_task(&new_spec, account, &ctx.name)?;
            let temp = TempXml::create(dir, &crate::service::task_xml_utf16(&xml))?;
            if ctx.xml()?.as_deref() != Some(&old_xml) {
                return Err("service changed before replacement".into());
            }
            ctx.ensure_stopped()?;
            runner.ensure_host_absent(dir)?;
            runner.point_junction(&stable.link, &new_dir)?;
            pointed = true;
            ctx.checked_output(
                "schtasks.exe",
                &[
                    "/Create",
                    "/TN",
                    &ctx.name,
                    "/XML",
                    temp.path.to_str().ok_or("non-UTF-8 XML path")?,
                    "/F",
                ],
            )
            .map_err(|e| format!("{e}; {}", elevation_hint(&new_exe, dir)))?;
            ctx.spec = new_spec.clone();
            let registered = ctx.xml()?.ok_or("updated task disappeared")?;
            task::verify_named_task(&registered, &ctx.spec, account, sid, &ctx.name)?;
            registered_xml = Some(registered);
        }
        ctx.ensure_stopped()?;
        if runner.host_status(dir, ctx.remaining()?.min(Duration::from_secs(2)))["running"] != false
        {
            return Err("a host appeared before service start; refusing start".into());
        }
        runner.ensure_host_absent(dir)?;
        ctx.start()?;
        let report = ctx.verify_running(pid)?;
        if report["server"]["version"].as_str() != Some(version) {
            return Err(format!(
                "updated service reports unexpected version: {report}"
            ));
        }
        Ok(report)
    })();
    if let Err(ref error) = result {
        // The update lock remains held throughout recovery. An unknown task or host is
        // never stopped or overwritten, even if the new registration returned an error.
        ctx.deadline = Instant::now() + Duration::from_secs(180);
        let rollback = (|| -> Result<(), String> {
            let current = ctx.xml()?.ok_or("task disappeared; refusing rollback")?;
            if current == old_xml {
                ctx.spec = old_spec.clone();
            } else {
                ctx.spec = new_spec.clone();
                if registered_xml.as_deref() != Some(current.as_str()) {
                    return Err("task definition changed or registration outcome is unknown; refusing rollback".into());
                }
                task::verify_named_task(&current, &ctx.spec, account, sid, &ctx.name)?;
            }
            if let Some(replacement_pid) = ctx.pid()? {
                // An instance is the replacement only when this update changed what the task
                // starts: its definition, or the junction of a task on the stable path.
                if current == old_xml && !(old_stable && pointed) {
                    return Err("old task has a running instance; refusing rollback".into());
                }
                if ctx.xml()?.as_deref() != Some(current.as_str()) {
                    return Err("task changed before rollback stop".into());
                }
                ctx.stop_expected(Some(replacement_pid))?;
            }
            ctx.ensure_stopped()?;
            if runner.host_status(dir, ctx.remaining()?.min(Duration::from_secs(2)))["running"]
                != false
            {
                return Err("a host is running; refusing rollback".into());
            }
            runner.ensure_host_absent(dir)?;
            if current != old_xml {
                let old_temp = TempXml::create(dir, &crate::service::task_xml_utf16(&old_xml))?;
                if ctx.xml()?.as_deref() != Some(current.as_str()) {
                    return Err("task changed before rollback registration".into());
                }
                ctx.ensure_stopped()?;
                runner.ensure_host_absent(dir)?;
                ctx.checked_output(
                    "schtasks.exe",
                    &[
                        "/Create",
                        "/TN",
                        &ctx.name,
                        "/XML",
                        old_temp.path.to_str().ok_or("non-UTF-8 XML path")?,
                        "/F",
                    ],
                )?;
            }
            ctx.spec = old_spec.clone();
            if ctx.xml()?.as_deref() != Some(old_xml.as_str()) {
                return Err("restored task definition differs from the original".into());
            }
            if pointed {
                ctx.ensure_stopped()?;
                runner.ensure_host_absent(dir)?;
                // Only a junction still pointing where this update put it is restored.
                if runner.junction_target(&stable.link)?.as_deref() != Some(new_dir.as_path()) {
                    return Err("the stable path changed; refusing to restore it".into());
                }
                match &link_before {
                    Some(target) => runner.point_junction(&stable.link, target)?,
                    None => runner.remove_junction(&stable.link)?,
                }
                if runner.junction_target(&stable.link)? != link_before {
                    return Err("the stable path was not restored".into());
                }
            }
            ctx.ensure_stopped()?;
            runner.ensure_host_absent(dir)?;
            if pid.is_some() {
                ctx.start()?;
                let restored = ctx.verify_running(pid)?;
                if restored["server"]["version"].as_str() != old_version.as_deref() {
                    return Err(format!(
                        "restored service reports unexpected version: {restored}"
                    ));
                }
            }
            Ok(())
        })();
        return Err(match (rollback, pid, old_version.as_deref()) {
            (Ok(()), Some(_), Some(old_version)) => {
                format!("update failed: {error}; rolled back to {old_version}")
            }
            (Ok(()), None, _) => format!(
                "update failed: {error}; rolled back to {old_installed_version}; service remains stopped"
            ),
            (Ok(()), Some(_), None) => format!(
                "update failed: {error}; rollback completed but the previous running version is unknown"
            ),
            (Err(e), _, _) => {
                format!(
                    "update failed: {error}; rollback refused or failed: {e}. {}",
                    recovery_commands(dir, &ctx.name, &old_xml, pid.is_some(), recovery_binary)
                )
            }
        });
    }
    result
}
