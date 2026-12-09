//! Updating an installed service to a new executable, with rollback to the old unit.
use super::*;

/// Update an installed systemd service whose old and new executables belong to this prefix.
pub fn update(
    dir: &Path,
    prefix: &Path,
    exe: &Path,
    version: &str,
) -> Result<Value, (i32, String)> {
    let account = service_account().map_err(|e| (1, e))?;
    let unit_dir = resolve_unit_dir(
        &ProcessRunner,
        std::env::var_os("XDG_CONFIG_HOME"),
        &account.home,
    )
    .map_err(|e| (1, e))?
    .ok_or((1, MANAGER_UNREACHABLE.to_owned()))?;
    update_with(
        &ProcessRunner,
        dir,
        &unit_dir,
        prefix,
        exe,
        version,
        &account.name,
    )
    .map_err(|e| (1, e))
}

pub(super) fn managed_exe(
    prefix: &Path,
    exe: &Path,
    version: Option<&str>,
) -> Result<PathBuf, String> {
    let root = std::fs::canonicalize(prefix).map_err(|e| format!("canonicalize prefix: {e}"))?;
    let exe = std::fs::canonicalize(exe).map_err(|e| format!("canonicalize executable: {e}"))?;
    let relative = exe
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
    if *name != std::ffi::OsStr::new("goat2-host")
        || version.is_some_and(|v| *installed != std::ffi::OsStr::new(v))
        || !std::fs::metadata(&exe)
            .map_err(|e| e.to_string())?
            .is_file()
    {
        return Err("executable name or version does not match managed installation".into());
    }
    Ok(exe)
}

pub(super) fn update_with(
    runner: &dyn ManagerRunner,
    dir: &Path,
    unit_dir: &Path,
    prefix: &Path,
    exe: &Path,
    version: &str,
    user: &str,
) -> Result<Value, String> {
    update_checked(runner, dir, unit_dir, prefix, exe, version, user, None)
}

/// [update], refused before any change unless the unit (read under the unit lock) still runs the
/// managed version `expected_old`: a remote activation planned against that version must not
/// replace a service another update switched in the meantime (#4765).
pub fn update_expecting(
    dir: &Path,
    prefix: &Path,
    exe: &Path,
    version: &str,
    expected_old: &str,
) -> Result<Value, (i32, String)> {
    let account = service_account().map_err(|e| (1, e))?;
    let unit_dir = resolve_unit_dir(
        &ProcessRunner,
        std::env::var_os("XDG_CONFIG_HOME"),
        &account.home,
    )
    .map_err(|e| (1, e))?
    .ok_or((1, MANAGER_UNREACHABLE.to_owned()))?;
    update_checked(
        &ProcessRunner,
        dir,
        &unit_dir,
        prefix,
        exe,
        version,
        &account.name,
        Some(expected_old),
    )
    .map_err(|e| (1, e))
}

#[allow(clippy::too_many_arguments)] // discipline-allow: suppression-reason update_with plus the planned old version (#4765)
pub(super) fn update_checked(
    runner: &dyn ManagerRunner,
    dir: &Path,
    unit_dir: &Path,
    prefix: &Path,
    exe: &Path,
    version: &str,
    user: &str,
    expected_old: Option<&str>,
) -> Result<Value, String> {
    let new_exe = managed_exe(prefix, exe, Some(version))?;
    let mut ctx = Context {
        runner,
        deadline: Instant::now() + Duration::from_secs(180),
        dir,
        unit_path: unit_dir.join(format!("{}.service", unit_base(dir))),
        unit: format!("{}.service", unit_base(dir)),
        user: user.into(),
        cache: Cache::default(),
    };
    let _lock = lock_unit(
        &unit_dir.join(format!(".{}.goat2.lock", ctx.unit)),
        ctx.deadline,
    )?;
    let old = snapshot_unit(&ctx.unit_path, dir)?;
    ctx.require_systemd()?;
    let exec = old
        .body
        .lines()
        .find_map(|s| s.strip_prefix("ExecStart="))
        .ok_or("unit has no ExecStart")?;
    let (old_exe, _) = unquote_first(exec).ok_or("invalid unit executable")?;
    if managed_exe(prefix, Path::new(&old_exe), None)? != Path::new(&old_exe) {
        return Err("installed executable path is not canonical; refusing update".into());
    }
    if let Some(expected) = expected_old {
        let registered = Path::new(&old_exe)
            .parent()
            .and_then(Path::file_name)
            .and_then(|v| v.to_str())
            .unwrap_or_default();
        if registered != expected {
            return Err(format!(
                "the service now runs {registered}, not {expected} as planned; refusing update"
            ));
        }
    }
    let env = old
        .body
        .lines()
        .find_map(|s| s.strip_prefix("Environment="))
        .ok_or("unit has no PATH")?;
    let (env, _) = unquote_first(env).ok_or("invalid unit PATH")?;
    let path_env = env.strip_prefix("PATH=").ok_or("invalid unit PATH")?;
    let body = render_unit(&Spec {
        exe: new_exe,
        data_dir: dir.to_owned(),
        port: 0,
        path_env: path_env.into(),
    })?;

    // Do not reload a stale job before proving that it is ours.
    ctx.verify_fragment()?;
    ctx.verify_loaded_values(&old.body)?;
    ctx.unchanged(&old.body)?;
    let report = ctx.report()?;
    let pid = report["mainPid"]
        .as_u64()
        .and_then(|p| u32::try_from(p).ok())
        .filter(|p| *p != 0)
        .filter(|_| report["running"] == true);
    let old_version = report["server"]["version"]
        .as_str()
        .filter(|v| !v.is_empty())
        .unwrap_or("")
        .to_owned();
    if let Some(pid) = pid {
        if old_version.is_empty() {
            return Err("running service has no verifiable version; refusing update".into());
        }
        ctx.verify_fragment()?;
        ctx.verify_loaded_values(&old.body)?;
        ctx.unchanged(&old.body)?;
        let again = ctx.report()?;
        if again["running"] != true || again["mainPid"].as_u64() != Some(pid.into()) {
            return Err("service changed before update; refusing stop".into());
        }
        // Read before the stop: a pid the kernel hands to another process is not the old host.
        let identity = runner.pid_identity(pid);
        let stop = runner.stop_host(dir, pid, ctx.remaining()?);
        let confirmed = stop.as_ref().is_ok_and(|stopped| {
            stopped["stopped"] == true && stopped["pid"].as_u64() == Some(pid.into())
        });
        if !confirmed {
            // A stop may consume the update deadline. Reinspection still needs its own budget.
            ctx.deadline = Instant::now() + Duration::from_secs(180);
            let error = match stop {
                Err(error) => error,
                Ok(value) => {
                    format!("service stop did not confirm the expected pid exited: {value}")
                }
            };
            let inspection = (|| -> Result<bool, String> {
                ctx.verify_fragment()?;
                ctx.verify_loaded_values(&old.body)?;
                if !displaced_matches(&ctx.unit_path, &old, dir) {
                    return Err("unit identity changed".into());
                }
                if runner.host_stopping(dir, pid, ctx.remaining()?.min(Duration::from_secs(2)))
                    == Ok(false)
                    && ctx.report().is_ok_and(|report| {
                        report["running"] == true
                            && report["mainPid"].as_u64() == Some(pid.into())
                            && report["server"]["version"].as_str() == Some(&old_version)
                    })
                {
                    return Ok(true);
                }
                let until = Instant::now() + runner.verification_timeout().min(ctx.remaining()?);
                while !runner.pid_gone(pid, identity.as_deref()) {
                    let remaining = until.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(format!("old pid {pid} has not been proven to exit"));
                    }
                    runner.wait_for_stop_poll(remaining.min(Duration::from_millis(200)));
                }
                ctx.verify_fragment()?;
                ctx.verify_loaded_values(&old.body)?;
                if !displaced_matches(&ctx.unit_path, &old, dir) {
                    return Err("unit identity changed".into());
                }
                ctx.require_idle(true)?;
                runner.ensure_host_absent(dir)?;
                Ok(false)
            })();
            match inspection {
                Ok(true) => {
                    // A stop that may have been delivered can still be processed after this probe
                    // (S9c final review P1): nothing was replaced, but never call it a clean abort.
                    return Err(format!(
                        "stop failed: {error}; old service still answered unchanged and nothing was replaced, but the stop may still be pending; if 'goat2-host service status' then shows it stopped: {}",
                        recovery_commands(&ctx, &old.body, true)
                    ));
                }
                Ok(false) => {}
                Err(inspect_error) => {
                    return Err(format!(
                        "stop failed: {error}; service state uncertain: {inspect_error}; manual recovery after verifying no foreign host or unit is present: {}",
                        recovery_commands(&ctx, &old.body, true)
                    ));
                }
            }
        }
    }
    let old_label = if old_version.is_empty() {
        Path::new(&old_exe)
            .parent()
            .and_then(Path::file_name)
            .and_then(|v| v.to_str())
            .unwrap_or(&old_exe)
    } else {
        &old_version
    };
    let mut replace_attempted = false;
    let mut replacement: Option<UnitSnapshot> = None;
    let result = (|| -> Result<Value, String> {
        if pid.is_some() {
            ctx.verify_fragment()?;
            ctx.verify_loaded_values(&old.body)?;
            ctx.unchanged(&old.body)?;
            ctx.require_idle(true)?;
            runner.ensure_host_absent(dir)?;
            // Cancel systemd's automatic restart only after confirming no process is in the job.
            ctx.run("systemctl", &["--user", "stop", &ctx.unit])?;
        } else {
            // A failed health check is not evidence that the data directory has no live host.
            // Never stop the manager job on this path: it may have started in the meantime.
            ctx.require_idle(false)?;
            runner.ensure_host_absent(dir)?;
            ctx.verify_fragment()?;
            ctx.verify_loaded_values(&old.body)?;
        }
        ctx.unchanged(&old.body)?;
        ctx.require_idle(false)?;
        runner.ensure_host_absent(dir)?;
        let tmp = unit_dir.join(format!(
            ".{}.goat2-conflict-{}",
            ctx.unit,
            uuid::Uuid::new_v4().simple()
        ));
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o644);
        }
        let mut file = options.open(&tmp).map_err(|e| e.to_string())?;
        if let Err(e) = file.write_all(body.as_bytes()) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.to_string());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o644))
                .map_err(|e| e.to_string())?;
        }
        drop(file);
        let new_snapshot = snapshot_unit(&tmp, dir)?;
        replace_attempted = true;
        replace_unit(&ctx, &tmp, Some(&old))?;
        replacement = Some(new_snapshot);
        ctx.run("systemctl", &["--user", "daemon-reload"])?;
        ctx.require_idle(false)?;
        runner.ensure_host_absent(dir)?;
        ctx.mutate("start")?;
        let until = Instant::now() + runner.verification_timeout();
        loop {
            let report = ctx.report()?;
            if report["running"] == true
                && pid.is_none_or(|old_pid| report["mainPid"].as_u64() != Some(old_pid.into()))
            {
                if report["server"]["version"].as_str() != Some(version) {
                    return Err(format!(
                        "updated service reports unexpected version: {report}"
                    ));
                }
                return Ok(report);
            }
            if Instant::now() >= until {
                return Err(format!(
                    "updated service did not verify as running: {report}"
                ));
            }
            std::thread::sleep(Duration::from_millis(200).min(ctx.remaining()?));
        }
    })();
    match result {
        Err(update_error) if pid.is_some() || replacement.is_some() || replace_attempted => {
            // Retain the service lock while giving recovery a fresh deadline.
            ctx.deadline = Instant::now() + Duration::from_secs(180);
            let rollback = rollback_update(
                &ctx,
                &old,
                &body,
                replacement.as_ref(),
                replace_attempted,
                pid,
                &old_version,
            );
            match rollback {
                Ok(()) => Err(format!(
                    "update failed: {update_error}; rolled back to {}",
                    old_label
                )),
                Err(error) => Err(format!(
                    "update failed: {update_error}; rollback failed: {error}; manual recovery after verifying no foreign host or unit is present: {}",
                    recovery_commands(&ctx, &old.body, pid.is_some())
                )),
            }
        }
        result => result,
    }
}

pub(super) fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub(super) fn recovery_commands(ctx: &Context<'_>, old_body: &str, restart: bool) -> String {
    let unit = shell_quote(&ctx.unit);
    let path = shell_quote(&ctx.unit_path.to_string_lossy());
    let dir = shell_quote(&ctx.dir.to_string_lossy());
    let action = if restart {
        format!("goat2-host service restart --data-dir {dir}; ")
    } else {
        String::new()
    };
    format!(
        "systemctl --user status {unit}; goat2-host service status --data-dir {dir}; printf '%s' {} > {path}; systemctl --user daemon-reload; {action}goat2-host service status --data-dir {dir}",
        shell_quote(old_body)
    )
}

pub(super) fn rollback_update(
    ctx: &Context<'_>,
    old: &UnitSnapshot,
    new_body: &str,
    replacement: Option<&UnitSnapshot>,
    replace_attempted: bool,
    old_pid: Option<u32>,
    old_version: &str,
) -> Result<(), String> {
    // An unsuccessful exchange can leave an uncertain entry; never replace it again.
    if replace_attempted && replacement.is_none() {
        return Err("unit replacement outcome is uncertain; refusing rollback".into());
    }
    let current = replacement.unwrap_or(old);
    if !displaced_matches(&ctx.unit_path, current, ctx.dir) {
        return Err("unit identity changed; refusing rollback".into());
    }
    ctx.verify_fragment()?;
    // A failed daemon-reload may leave either of our exact definitions loaded.
    if let Err(error) = ctx.verify_loaded_values(&old.body) {
        if replacement.is_none() {
            return Err(error);
        }
        ctx.verify_loaded_values(new_body)?;
    }
    let report = ctx.report()?;
    if report["running"] == true {
        let pid = report["mainPid"]
            .as_u64()
            .and_then(|p| u32::try_from(p).ok())
            .filter(|p| *p != 0)
            .ok_or("invalid running PID")?;
        ctx.verify_fragment()?;
        if let Err(error) = ctx.verify_loaded_values(&old.body) {
            if replacement.is_none() {
                return Err(error);
            }
            ctx.verify_loaded_values(new_body)?;
        }
        if !displaced_matches(&ctx.unit_path, current, ctx.dir) {
            return Err("unit identity changed; refusing stop".into());
        }
        let again = ctx.report()?;
        if again["running"] != true || again["mainPid"].as_u64() != Some(pid.into()) {
            return Err("host changed; refusing stop".into());
        }
        let stopped = ctx.runner.stop_host(ctx.dir, pid, ctx.remaining()?)?;
        if stopped["stopped"] != true || stopped["pid"].as_u64() != Some(pid.into()) {
            return Err("rollback stop did not confirm expected PID".into());
        }
        ctx.require_idle(true)?;
        ctx.runner.ensure_host_absent(ctx.dir)?;
        ctx.verify_fragment()?;
        if let Err(error) = ctx.verify_loaded_values(&old.body) {
            if replacement.is_none() {
                return Err(error);
            }
            ctx.verify_loaded_values(new_body)?;
        }
        if !displaced_matches(&ctx.unit_path, current, ctx.dir) {
            return Err("unit identity changed; refusing manager stop".into());
        }
        ctx.require_idle(true)?;
        ctx.runner.ensure_host_absent(ctx.dir)?;
        ctx.run("systemctl", &["--user", "stop", &ctx.unit])?;
    } else {
        ctx.require_idle(false)?;
        ctx.runner.ensure_host_absent(ctx.dir)?;
    }
    ctx.require_idle(false)?;
    ctx.runner.ensure_host_absent(ctx.dir)?;
    if !displaced_matches(&ctx.unit_path, current, ctx.dir) {
        return Err("unit identity changed; refusing restore".into());
    }
    if replacement.is_some() {
        let tmp = ctx
            .unit_path
            .parent()
            .ok_or("unit has no parent")?
            .join(format!(
                ".{}.goat2-conflict-{}",
                ctx.unit,
                uuid::Uuid::new_v4().simple()
            ));
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o644);
        }
        let mut file = options.open(&tmp).map_err(|e| e.to_string())?;
        file.write_all(old.body.as_bytes())
            .map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o644))
                .map_err(|e| e.to_string())?;
        }
        drop(file);
        replace_unit(ctx, &tmp, Some(current))?;
    }
    ctx.run("systemctl", &["--user", "daemon-reload"])?;
    ctx.require_idle(false)?;
    ctx.runner.ensure_host_absent(ctx.dir)?;
    if old_pid.is_none() {
        ctx.verify_fragment()?;
        ctx.verify_loaded_values(&old.body)?;
        ctx.unchanged(&old.body)?;
        ctx.require_idle(false)?;
        ctx.runner.ensure_host_absent(ctx.dir)?;
        return Ok(());
    }
    ctx.mutate("start")?;
    let until = Instant::now() + ctx.runner.verification_timeout();
    loop {
        let report = ctx.report()?;
        if report["running"] == true
            && report["mainPid"]
                .as_u64()
                .is_some_and(|pid| Some(pid) != old_pid.map(u64::from))
        {
            if report["server"]["version"].as_str() != Some(old_version) {
                return Err(format!(
                    "rollback service reports unexpected version: {report}"
                ));
            }
            return Ok(());
        }
        if Instant::now() >= until {
            return Err(format!(
                "rollback service did not verify as running: {report}"
            ));
        }
        std::thread::sleep(Duration::from_millis(200).min(ctx.remaining()?));
    }
}
