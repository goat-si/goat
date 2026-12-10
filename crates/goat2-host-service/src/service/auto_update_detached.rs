//! Place and watch detached server update processes.

use super::*;

/// Where the detached updater runs (see [updater_placement]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UpdaterPlacement {
    /// Its own transient systemd user unit (`systemd-run --user`).
    TransientUnit,
    /// Its own one-shot Windows scheduled task, in a Job Object of its own
    /// ([super::super::windows_detached::start_transient_task]).
    TransientTask,
    /// Its own process group, in this process's cgroup.
    ProcessGroup,
    /// Nowhere: it would die with the service it restarts.
    Refuse,
}

/// The host's systemd unit uses `KillMode=mixed` on purpose: a stop sends SIGTERM to the host and
/// then SIGKILL to everything left in the unit's cgroup, so the engines and tools it started end
/// with it. A detached updater is the one child that must outlive that stop (it triggers it), so
/// it runs in a transient unit of its own. A process group does not leave the cgroup: it is only
/// safe when restarting this host does not stop the unit around it ([Containment]: no service, or
/// a service whose main process is not this host). Otherwise, or when that cannot be read, the
/// update is refused.
///
/// On Windows a host that runs as a scheduled task (`windows_task`) is inside the task's Job Object,
/// which refuses breakaway: the updater runs as a one-shot task of its own (the counterpart of the
/// transient unit). Any other host starts it directly in its own process group
/// ([super::super::windows_detached::spawn_detached]).
pub(crate) fn updater_placement(
    linux: bool,
    windows_task: bool,
    user_manager: bool,
    systemd_run: bool,
    containment: impl FnOnce() -> Containment,
) -> UpdaterPlacement {
    if windows_task {
        return UpdaterPlacement::TransientTask;
    }
    if !linux {
        return UpdaterPlacement::ProcessGroup;
    }
    if user_manager && systemd_run {
        return UpdaterPlacement::TransientUnit;
    }
    match containment() {
        Containment::Free | Containment::Foreign => UpdaterPlacement::ProcessGroup,
        Containment::Bound => UpdaterPlacement::Refuse,
    }
}

/// [updater_placement] for this process, with the user manager answering on `bus_env`.
pub(super) fn placement_here(
    bus_env: Option<&super::super::systemd::ManagerEnv>,
) -> UpdaterPlacement {
    updater_placement(
        cfg!(target_os = "linux"),
        in_windows_service_task(),
        bus_env.is_some(),
        which("systemd-run").is_some(),
        || {
            let cgroup = std::fs::read_to_string("/proc/self/cgroup").ok();
            #[cfg(unix)]
            let bound = vec![std::process::id(), std::os::unix::process::parent_id()];
            #[cfg(not(unix))]
            let bound = vec![std::process::id()];
            containment(cgroup.as_deref(), &bound, |unit, user| {
                unit_main_pid(unit, user.then_some(bus_env).flatten())
            })
        },
    )
}

/// The `MainPID` of systemd unit `unit` (a user unit through `user_env`, else the system manager);
/// None when it cannot be read (a user unit without a reachable user manager included).
fn unit_main_pid(unit: &str, user_env: Option<&super::super::systemd::ManagerEnv>) -> Option<u32> {
    use std::process::{Command, Stdio};
    let mut cmd = Command::new("systemctl");
    {
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        cmd.no_console_window();
    }
    if let Some(env) = user_env {
        with_manager_env(&mut cmd, env);
        cmd.arg("--user");
    } else if unit.contains('@') && unit.starts_with("user") {
        return None;
    }
    cmd.args(["show", "-p", "MainPID", unit])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let out = bounded_output(cmd).filter(|out| out.status.success())?;
    super::super::systemd::property_value(&String::from_utf8_lossy(&out.stdout), "MainPID")
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// Whether this host runs as a Windows scheduled task: the task passes `--service-unit`, which
/// `goat2-host` turns into `GOAT2_SERVICE_UNIT` before anything else runs.
fn in_windows_service_task() -> bool {
    cfg!(windows) && std::env::var_os("GOAT2_SERVICE_UNIT").is_some_and(|unit| !unit.is_empty())
}

/// The environment that reaches this user's systemd manager, when that manager answers: the
/// process's own `XDG_RUNTIME_DIR`/`DBUS_SESSION_BUS_ADDRESS`, completed from `/run/user/<uid>`
/// for a host started without them (SSH, cron). A session bus without a user manager behind it
/// (WSL2, containers, non-systemd desktops) is not enough: `systemctl --user show-environment` must
/// answer (#4768).
pub(super) fn user_bus_env() -> Option<super::super::systemd::ManagerEnv> {
    let env = super::super::systemd::user_manager_env();
    let runtime = match env.iter().find(|(key, _)| *key == "XDG_RUNTIME_DIR") {
        Some((_, value)) => value.clone()?,
        None => std::env::var_os("XDG_RUNTIME_DIR")?,
    };
    let bus = std::path::Path::new(&runtime).join("bus").exists();
    user_manager_answers(bus, || {
        use std::process::{Command, Stdio};
        let mut cmd = Command::new("systemctl");
        {
            use goat2_engine_api::spawn_guard::NoConsoleWindow;
            cmd.no_console_window();
        }
        with_manager_env(&mut cmd, &env);
        cmd.args(["--user", "show-environment"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        bounded_output(cmd).is_some_and(|out| out.status.success())
    })
    .then_some(env)
}

/// A user manager is reachable only when its bus exists and it answers `probe`.
pub(crate) fn user_manager_answers(bus_exists: bool, probe: impl FnOnce() -> bool) -> bool {
    bus_exists && probe()
}

/// Applies [super::super::systemd::ManagerEnv] to a command: sets or removes each variable.
pub(super) fn with_manager_env(
    cmd: &mut std::process::Command,
    env: &super::super::systemd::ManagerEnv,
) {
    for (key, value) in env {
        match value {
            Some(value) => cmd.env(key, value),
            None => cmd.env_remove(key),
        };
    }
}

/// Starts [server_update_argv] so it outlives the service restart it triggers: on Linux in its
/// own transient systemd user unit when `systemd-run` and the user manager are there (see
/// [updater_placement]; the unit is confirmed created before this returns), else in its own
/// process group where that is safe; on Windows, from a host running as a scheduled task, as a
/// one-shot task of its own, else as a detached process. Output goes to `log`. The updater carries
/// a fence (`--fence-file`, [super::super::updater_fence]); the receiver resolves once it can no longer stop
/// this server: it ended (the process itself, its systemd unit read with `systemctl --user show`, or
/// its task read through the Task Scheduler COM API), or its fence was revoked (an unconfirmed start
/// at once, a confirmed one at its deadline). A read that fails never counts as ended.
pub fn start_detached_server_update(
    exe: &std::path::Path,
    data_dir: &std::path::Path,
    version: &str,
    log: &std::path::Path,
    not_after_ms: u64,
) -> Result<UpdaterWatch, String> {
    start_detached_server_update_from(exe, data_dir, version, None, log, not_after_ms, None)
}

/// Whether a server updater this host started may still be running ([super::super::updater_fence::running]).
/// While it does no other server updater starts and the fleet updater starts no other update here.
#[must_use]
pub fn server_updater_running() -> bool {
    super::super::updater_fence::running(unix_ms_now())
}

/// Whether a server updater this host started may still stop or restart this server: admission
/// stays closed while it does ([super::super::updater_fence::may_stop]).
#[must_use]
pub fn server_stop_possible() -> bool {
    super::super::updater_fence::may_stop(unix_ms_now())
}

/// The claim of the server updater lease; dropped while `armed` (the updater never started), it is
/// released.
pub(crate) struct UpdaterClaim {
    generation: u64,
    armed: bool,
}

impl Drop for UpdaterClaim {
    fn drop(&mut self) {
        if self.armed {
            super::super::updater_fence::release(self.generation);
        }
    }
}

/// Claims the server updater lease until the deadline and grace from now, or says another server
/// update runs here.
#[cfg(test)]
pub(crate) fn claim_server_updater() -> Result<UpdaterClaim, String> {
    let now = unix_ms_now();
    let deadline = u64::try_from(UPDATER_DEADLINE.as_millis()).unwrap_or(u64::MAX);
    claim_server_updater_until(now, now.saturating_add(deadline))
}

/// [claim_server_updater] for an updater with deadline `not_after_ms` (never earlier than `now`).
fn claim_server_updater_until(now: u64, not_after_ms: u64) -> Result<UpdaterClaim, String> {
    let until = not_after_ms
        .max(now)
        .saturating_add(super::super::updater_fence::grace_ms());
    super::super::updater_fence::claim(now, until).map(|generation| UpdaterClaim {
        generation,
        armed: true,
    })
}

/// Tests that claim the server updater lease take this first (one process-wide claim).
#[cfg(test)]
pub(crate) static CLAIM_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// How the Update dialog's own server update is let go ([start_detached_server_update_from]).
#[derive(Debug, Clone, Copy)]
pub struct DialogRelease<'a> {
    /// `--go-file`: the updater switches, stops or restarts nothing until this file exists; the
    /// dialog's host writes it once the apply answered.
    pub go_file: &'a std::path::Path,
    /// `--interrupt-running`: a person's "Force update now" (#4750); the restart does not wait for
    /// working threads.
    pub interrupt_running: bool,
}

/// [start_detached_server_update] from the release source `base_url` (`--base-url`) when given,
/// else this build's own: the Update dialog applies the release its check read there, let go as
/// `dialog` says ([DialogRelease]).
pub fn start_detached_server_update_from(
    exe: &std::path::Path,
    data_dir: &std::path::Path,
    version: &str,
    base_url: Option<&str>,
    log: &std::path::Path,
    not_after_ms: u64,
    dialog: Option<DialogRelease<'_>>,
) -> Result<UpdaterWatch, String> {
    start_detached_server_update_with(
        exe,
        data_dir,
        version,
        base_url.map(UpdateSource::BaseUrl),
        log,
        not_after_ms,
        dialog,
    )
}

/// Where the detached updater takes its release from.
#[derive(Debug, Clone, Copy)]
pub enum UpdateSource<'a> {
    /// `--base-url`: download and verify it there.
    BaseUrl(&'a str),
    /// `--archive`: a release archive kept beside its signed checksums by `update --stage-only`
    /// (`crate::update::kept_release`), verified again offline.
    Archive(&'a std::path::Path),
}

/// [start_detached_server_update_from] with an explicit [UpdateSource] (None: this build's own).
pub fn start_detached_server_update_with(
    exe: &std::path::Path,
    data_dir: &std::path::Path,
    version: &str,
    source: Option<UpdateSource<'_>>,
    log: &std::path::Path,
    not_after_ms: u64,
    dialog: Option<DialogRelease<'_>>,
) -> Result<UpdaterWatch, String> {
    use std::process::{Command, Stdio};
    let mut claim = claim_server_updater_until(unix_ms_now(), not_after_ms)?;
    // A malformed policy variable stops the update here instead of reaching the updater as "unset".
    let mldsa65_policy = crate::update::pq::policy_from_env()?;
    let mut argv = server_update_argv(exe, data_dir, version, not_after_ms, mldsa65_policy);
    match source {
        Some(UpdateSource::BaseUrl(base_url)) => {
            argv.extend(["--base-url".to_owned(), base_url.to_owned()]);
        }
        Some(UpdateSource::Archive(archive)) => {
            argv.extend([
                "--archive".to_owned(),
                archive.to_string_lossy().into_owned(),
            ]);
        }
        None => {}
    }
    if let Some(dialog) = dialog {
        argv.extend([
            "--go-file".to_owned(),
            dialog.go_file.to_string_lossy().into_owned(),
        ]);
        if dialog.interrupt_running {
            argv.push("--interrupt-running".to_owned());
        }
    }
    super::super::updater_fence::sweep_fences(data_dir, std::time::SystemTime::now());
    let fence = super::super::updater_fence::fence_path(data_dir, claim.generation);
    argv.extend([
        "--fence-file".to_owned(),
        fence.to_string_lossy().into_owned(),
    ]);
    let out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .map_err(|e| format!("cannot open {}: {e}", log.display()))?;
    let err = out.try_clone().map_err(|e| e.to_string())?;
    // `systemd-run --user` needs a running user manager that answers on its session bus.
    let bus_env = user_bus_env();
    let placement = placement_here(bus_env.as_ref());
    if placement == UpdaterPlacement::Refuse {
        return Err("cannot start the server update outside this service: no reachable systemd user manager or systemd-run, and an updater left in the service would be killed by the restart it triggers".into());
    }
    let generation = claim.generation;
    let plan = |confirmed| super::super::updater_fence::WatchPlan {
        generation,
        fence: Some(fence.clone()),
        confirmed,
        not_after_ms,
    };
    if placement == UpdaterPlacement::TransientTask {
        return start_server_update_task(&argv, log, plan, claim);
    }
    let in_unit = placement == UpdaterPlacement::TransientUnit;
    let bus_env = bus_env.unwrap_or_default();
    // A new name per start: a unit from an earlier attempt is never mistaken for this one.
    let unit = format!("goat2-auto-update-{}-{}", std::process::id(), unix_ms_now());
    let mut cmd = Command::new(if in_unit { "systemd-run" } else { &argv[0] });
    if in_unit {
        with_manager_env(&mut cmd, &bus_env);
        cmd.args(super::super::updater_fence::systemd_run_args(
            &unit,
            log,
            |name| std::env::var_os(name).is_some(),
            &argv,
        ));
    } else {
        cmd.args(&argv[1..]);
    }
    {
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        // No console window anywhere; on Windows spawn_detached adds its own group and breakaway.
        cmd.no_console_window();
    }
    cmd.stdin(Stdio::null()).stdout(out).stderr(err);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Its own process group: a service manager stopping this host's group (launchd) leaves it.
        cmd.process_group(0);
    }
    // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
    #[cfg(windows)]
    let spawned = super::super::windows_detached::spawn_detached(&mut cmd);
    #[cfg(not(windows))]
    let spawned = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn());
    let mut child = spawned.map_err(|e| format!("could not start the server update: {e}"))?;
    let mut confirmed = true;
    if in_unit {
        // systemd-run exits 0 once the manager has created and started the unit. Any other end
        // (a nonzero exit: a refusal, or an accepted start whose reply was lost; or no answer) is
        // uncertain: the unit is asked to stop, its fence is revoked at once (a late start can then
        // stop or restart nothing) and it is watched until it reads ended.
        let stop_env = bus_env.clone();
        let stop_unit = unit.clone();
        confirmed = confirm_unit_started(&mut child, Duration::from_secs(15), move || {
            let mut stop = Command::new("systemctl");
            {
                use goat2_engine_api::spawn_guard::NoConsoleWindow;
                stop.no_console_window();
            }
            with_manager_env(&mut stop, &stop_env);
            stop.args(["--user", "stop", &stop_unit])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let _ = bounded_output(stop);
        });
        if !confirmed {
            use std::io::Write;
            if let Ok(mut file) = std::fs::OpenOptions::new().append(true).open(log) {
                let _ = writeln!(
                    file,
                    "systemd-run did not confirm the server update unit {unit}; its fence is revoked, so it restarts nothing if it starts late"
                );
            }
            tracing::warn!(
                unit,
                "auto-update: systemd-run did not confirm the updater unit; revoking its fence"
            );
        }
    }
    // Watch it from a thread (never wait on it here). Under systemd-run the client returns at once
    // while the update runs on in its own unit: then the unit is what is watched.
    let (ended, done) = tokio::sync::oneshot::channel();
    let plan = plan(confirmed);
    let release_after_ms = plan.release_after_ms();
    let watched = std::sync::Mutex::new(Some(child));
    // From here the watcher owns the claim: it releases it on the updater's end or at its bound.
    claim.armed = false;
    std::thread::spawn(move || {
        // A confirmed unit exists; an unconfirmed one counts only once it was seen loaded.
        let mut seen = confirmed;
        super::super::updater_fence::watch(
            &plan,
            |until| {
                wait_for_child_exit(&watched, until)
                    && (!in_unit || wait_for_unit_end(&unit, &bus_env, until, &mut seen))
            },
            move || {
                let _ = ended.send(());
            },
        );
    });
    Ok(UpdaterWatch {
        done,
        release_after_ms,
    })
}

/// [start_detached_server_update_with] from a host that runs as a Windows scheduled task: the
/// updater runs as a one-shot task of its own. A start Task Scheduler did not confirm has its fence
/// revoked at once (if it comes up late it restarts nothing). The task is removed once it is over or
/// the watch's bound passed.
fn start_server_update_task(
    argv: &[String],
    log: &std::path::Path,
    plan: impl FnOnce(bool) -> super::super::updater_fence::WatchPlan,
    mut claim: UpdaterClaim,
) -> Result<UpdaterWatch, String> {
    use super::super::windows_detached as detached;
    const PREFIX: &str = "goat2-auto-update";
    let name = detached::transient_task_name(PREFIX, std::process::id(), unix_ms_now().into());
    let task = detached::start_transient_task(
        &super::super::task::ProcessRunner,
        argv,
        log,
        PREFIX,
        &name,
    )
    .map_err(|e| format!("could not start the server update: {e}"))?;
    if !task.confirmed {
        use std::io::Write;
        if let Ok(mut file) = std::fs::OpenOptions::new().append(true).open(log) {
            let _ = writeln!(
                file,
                "Task Scheduler did not confirm the server update task {name}; its fence is revoked, so it restarts nothing if it starts late"
            );
        }
        tracing::warn!(
            task = name,
            "auto-update: Task Scheduler did not confirm the updater task; revoking its fence"
        );
    }
    let plan = plan(task.confirmed);
    let release_after_ms = plan.release_after_ms();
    let (ended, done) = tokio::sync::oneshot::channel();
    // From here the watcher owns the claim: it releases it once the task is over or at its bound.
    claim.armed = false;
    std::thread::spawn(move || {
        let runner = super::super::task::ProcessRunner;
        let not_after_ms = plan.not_after_ms;
        super::super::updater_fence::watch(
            &plan,
            |until| {
                task_over_by(
                    &runner,
                    &task.name,
                    task.confirmed,
                    not_after_ms,
                    until,
                    unix_ms_now,
                    Duration::from_secs(5),
                )
            },
            move || {
                let _ = ended.send(());
            },
        );
        detached::delete_task(&runner, &task.name);
    });
    Ok(UpdaterWatch {
        done,
        release_after_ms,
    })
}

/// Polls a one-shot task until it is over ([super::super::windows_detached::task_is_over]): true, or false
/// once `until_ms` passed first. A read that fails is retried, never read as an end.
pub(crate) fn task_over_by(
    runner: &dyn super::super::task::Runner,
    name: &str,
    confirmed: bool,
    not_after_ms: u64,
    until_ms: u64,
    now_ms: impl Fn() -> u64 + Copy,
    step: Duration,
) -> bool {
    use super::super::windows_detached as detached;
    super::super::updater_fence::poll_until(until_ms, step, now_ms, || {
        detached::task_end(runner, name)
            .is_ok_and(|end| detached::task_is_over(end, confirmed, now_ms(), not_after_ms))
    })
}

/// Waits up to `timeout` for the `systemd-run` client. `true`: it exited 0, the manager created
/// the unit. `false`: anything else (a nonzero exit cannot tell a refusal from a start whose reply
/// was lost; no answer is killed); `stop` then asks the manager to stop the unit in case it came
/// up, and the caller treats the unit as possibly started.
pub(super) fn confirm_unit_started(
    child: &mut std::process::Child,
    timeout: Duration,
    stop: impl FnOnce(),
) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return true,
            Ok(Some(_)) => {
                stop();
                return false;
            }
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                stop();
                return false;
            }
        }
    }
}

/// Polls the child until it has exited (then reaps it): true, or false once the wall clock passed
/// `until_ms` first. Errors are retried, never read as an end.
fn wait_for_child_exit(
    child: &std::sync::Mutex<Option<std::process::Child>>,
    until_ms: u64,
) -> bool {
    super::super::updater_fence::poll_until(
        until_ms,
        Duration::from_millis(500),
        unix_ms_now,
        || {
            let mut slot = child.lock().unwrap_or_else(|e| e.into_inner());
            let Some(running) = slot.as_mut() else {
                return true;
            };
            if let Ok(Some(_)) = running.try_wait() {
                *slot = None;
                return true;
            }
            false
        },
    )
}

/// Runs a short `systemctl` command under the spawn lock and gives it 10 s; a hung one is killed
/// and counts as no answer.
fn bounded_output(mut cmd: std::process::Command) -> Option<std::process::Output> {
    let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()).ok()?;
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return child.wait_with_output().ok(),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(100));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Polls a transient user unit until it is no longer active (a collected unit reads `inactive`):
/// true, or false once `until_ms` passed first. A failed or hung read is never an end, and neither is
/// a unit systemd does not know (`LoadState=not-found`) unless it was confirmed started or `seen`
/// loaded before: an unconfirmed start whose unit never appeared may still come up (#4768).
fn wait_for_unit_end(
    unit: &str,
    bus_env: &super::super::systemd::ManagerEnv,
    until_ms: u64,
    seen: &mut bool,
) -> bool {
    use std::process::{Command, Stdio};
    super::super::updater_fence::poll_until(until_ms, Duration::from_secs(5), unix_ms_now, || {
        let mut cmd = Command::new("systemctl");
        // No --value: systemd before 230 rejects it (see systemd::property_value).
        with_manager_env(&mut cmd, bus_env);
        cmd.args([
            "--user",
            "show",
            "-p",
            "ActiveState",
            "-p",
            "LoadState",
            unit,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
        let Some(text) = bounded_output(cmd)
            .filter(|out| out.status.success())
            .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
        else {
            return false;
        };
        let read = |key| {
            super::super::systemd::property_value(&text, key)
                .ok()
                .map(|v| v.trim().to_owned())
        };
        unit_reads_ended(
            read("ActiveState").as_deref(),
            read("LoadState").as_deref(),
            seen,
        )
    })
}

/// One `systemctl show` read of a transient unit: whether it has ended. `seen` records that the unit
/// was confirmed started or once read loaded; until then `not-found` is no end.
pub(crate) fn unit_reads_ended(active: Option<&str>, load: Option<&str>, seen: &mut bool) -> bool {
    if load.is_some_and(|load| load != "not-found") {
        *seen = true;
    }
    matches!(active, Some("inactive" | "failed")) && *seen
}

fn which(program: &str) -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH")?;
    goat2_engine_api::path_env::executable_folders(&path)
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
}
