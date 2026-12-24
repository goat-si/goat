//! The install, restart and uninstall commands.
use super::*;

pub(super) fn execute(
    runner: &dyn ManagerRunner,
    command: ServiceCommand,
    dir: &Path,
    unit_dir: &Path,
    exe: &Path,
    user: &str,
    path_env: &str,
) -> Result<Value, String> {
    let ctx = Context {
        runner,
        deadline: Instant::now() + Duration::from_secs(60),
        dir,
        unit_path: unit_dir.join(format!("{}.service", unit_base(dir))),
        unit: format!("{}.service", unit_base(dir)),
        user: user.into(),
        cache: Cache::default(),
    };
    std::fs::create_dir_all(unit_dir).map_err(|e| e.to_string())?;
    let _lock = lock_unit(
        &unit_dir.join(format!(".{}.goat2.lock", ctx.unit)),
        ctx.deadline,
    )?;
    if command != ServiceCommand::Status {
        // A foreign definition is refused before the manager is asked anything.
        ctx.definition()?;
        ctx.require_systemd()?;
    }
    match command {
        ServiceCommand::Status => ctx.report(),
        ServiceCommand::Install {
            no_start,
            allow_dev_binary,
        } => {
            if !allow_dev_binary && bad_binary(exe) {
                return Err("refusing binary under a temporary or cargo target directory; use --allow-dev-binary".into());
            }
            let spec = Spec {
                exe: exe.to_path_buf(),
                data_dir: dir.to_path_buf(),
                port: 0,
                path_env: path_env.into(),
            };
            let body = render_unit(&spec)?;
            if !validate_definition(&body, dir) {
                return Err("executable must be named goat2-host".into());
            }
            // Refuse foreign units before even enabling linger.
            let existing = ctx.definition()?;
            let original = if existing {
                Some(snapshot_unit(&ctx.unit_path, dir)?)
            } else {
                None
            };
            if existing {
                ctx.verify_loaded()?;
            } else {
                let load = ctx.show("LoadState")?;
                let active = ctx.show("ActiveState")?;
                let fragment = ctx.show("FragmentPath")?;
                let absent = load.trim() == "not-found"
                    && matches!(active.trim(), "inactive" | "dead")
                    && fragment.trim().is_empty();
                if !absent {
                    ctx.verify_fragment()?;
                    ctx.verify_loaded_values(&body)?;
                }
            }
            // Refuse an unexpectedly loaded unit from a different file.
            let fragment = ctx.show("FragmentPath")?;
            let fragment = fragment.trim();
            if !fragment.is_empty() && Path::new(fragment) != ctx.unit_path {
                return Err(format!(
                    "service name belongs to another definition {fragment}"
                ));
            }
            ctx.no_dropins()?;
            ctx.prerequisites()?;
            std::fs::create_dir_all(unit_dir).map_err(|e| e.to_string())?;
            goat2_host_kit::data_dir::prepare_data_dir(dir).map_err(|e| e.to_string())?;
            if let Some(original) = &original {
                ctx.unchanged(&original.body)?;
            }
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
                if let Err(e) = file.set_permissions(std::fs::Permissions::from_mode(0o644)) {
                    drop(file);
                    let _ = std::fs::remove_file(&tmp);
                    return Err(e.to_string());
                }
            }
            drop(file);
            replace_unit(&ctx, &tmp, original.as_ref())?;
            ctx.run("systemctl", &["--user", "daemon-reload"])?;
            ctx.mutate("enable")?;
            if no_start {
                return ctx.report();
            }
            ctx.mutate("restart")?;
            verify_running(&ctx)
        }
        ServiceCommand::Restart => {
            ctx.definition()?
                .then_some(())
                .ok_or("service is not installed")?;
            ctx.verify_loaded()?;
            ctx.prerequisites()?;
            ctx.mutate("restart")?;
            verify_running(&ctx)
        }
        ServiceCommand::Uninstall => {
            if !ctx.definition()? {
                return Ok(json!({"installed": false, "running":false}));
            }
            let original = snapshot_unit(&ctx.unit_path, dir)?;
            ctx.verify_loaded()?;
            // Lingering is only needed to run a service, never to remove one.
            ctx.run("systemctl", &["--user", "show-environment"])?;
            ctx.mutate("stop")?;
            ctx.mutate("disable")?;
            ctx.unchanged(&original.body)?;
            remove_unit(&ctx, &original)?;
            ctx.run("systemctl", &["--user", "daemon-reload"])?;
            Ok(json!({"installed":false,"running":false}))
        }
    }
}

pub(super) fn verify_running(ctx: &Context<'_>) -> Result<Value, String> {
    let until = Instant::now() + ctx.runner.verification_timeout();
    loop {
        let report = ctx.report()?;
        if report["running"] == true {
            return Ok(report);
        }
        if Instant::now() >= until {
            return Err(format!("service did not verify as running: {report}"));
        }
        std::thread::sleep(Duration::from_millis(200).min(ctx.remaining()?));
    }
}
