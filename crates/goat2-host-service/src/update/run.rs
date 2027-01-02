//! The `update` command flow: publish, switch launchers and restart the server when approved.
use super::*;

/// Install a release and, when explicitly approved, update its running service.
/// With `--stage-only`, verifies and publishes into `<prefix>/versions/<version>` without
/// touching launchers or restarting any running service.
pub fn run(options: &Options) -> Result<String, String> {
    let _update_lock =
        activation::lock_update_within(&options.prefix, std::time::Duration::from_secs(2))?;
    let home = crate::config::home_dir();
    #[cfg(unix)]
    let bin = (home.as_deref().ok_or("no HOME for launchers")?).join(".local/bin");
    #[cfg(not(unix))]
    let bin = options.prefix.join("bin");
    // An update that died part way through a launcher switch is settled first (#4768).
    let recovered = activation::recover_for_bin(
        &options.prefix,
        &bin,
        home.as_deref(),
        now_unix_ms(),
        |pid| crate::host_process::process_gone(pid) != Some(true),
        |target| switch_launchers(&options.prefix, &bin, target),
    )?;
    let (
        StagedRelease {
            version,
            target,
            relocated_host,
        },
        stage,
    ) = stage_and_publish_keeping_stage(options)?;
    if options.stage_only {
        return Ok(format!(
            "Staged {version} at {}; launchers and service unchanged.",
            target.display()
        ));
    }
    if let Some(go) = &options.go_file {
        wait_for_go(|| go.exists(), std::thread::sleep);
    }
    let mut previous = None;
    let mut activated = false;
    let mut result = activate(
        options,
        &bin,
        &version,
        &target,
        &mut previous,
        &mut activated,
    );
    if result.is_ok() {
        if activated && !options.no_delta {
            keep_delta_base(&options.prefix, &version, &stage);
        }
        finalize_relocation_handoff(&options.prefix, relocated_host.as_ref(), activated);
        let note = collect_versions(
            options,
            &bin,
            &version,
            &target,
            previous.as_ref(),
            relocated_host.as_ref(),
        );
        if let (Ok(done), Some(note)) = (&mut result, note) {
            done.push(' ');
            done.push_str(&note);
        }
    }
    match recovered {
        Some(note) => result.map(|done| format!("{done} (Earlier: {note}.)")),
        None => result,
    }
}

/// Keeps the archive the now active `version` came from as the base of the next delta update. Without
/// it that update downloads the full archive, so a failure here is only reported.
pub(super) fn keep_delta_base(prefix: &Path, version: &str, stage: &Stage) {
    let Some((_, asset)) = release_source::host_platform() else {
        return;
    };
    if let Err(e) = delta_base::store(prefix, version, &asset, &stage.root.join("archive")) {
        tracing::warn!(error = %e, "update: could not keep the release archive for delta updates");
    }
}

/// Atomically updates `<prefix>/relocated/.active-binary.json` only when activation actually
/// completed (never on a pending/declined restart) so the pointer never drifts ahead of the
/// active installation.
pub(super) fn finalize_relocation_handoff(
    prefix: &Path,
    relocated: Option<&relocation::RelocatedBinary>,
    activated: bool,
) {
    if !activated {
        return;
    }
    let Some(relocated) = relocated else {
        return;
    };
    let root = relocation::relocation_root(prefix);
    if let Err(e) = relocation::handoff_active_pointer(&root, relocated) {
        tracing::warn!(
            path = %relocated.path.display(),
            error = %e,
            "update: could not update content-addressed active binary pointer"
        );
    }
}

/// Prunes obsolete generations inside `<prefix>/relocated/` independently of Unix service
/// definition discovery, strictly preserving `current_exe()`, the newly staged target, and
/// `.active-binary.json` (failing closed on corrupt pointers).
fn prune_relocated_versions(
    prefix: &Path,
    target: &Path,
    relocated: Option<&relocation::RelocatedBinary>,
) {
    let root = relocation::relocation_root(prefix);
    if !root.is_dir() {
        return;
    }
    let exe = std::env::current_exe().ok();
    let mut protected: Vec<&Path> = vec![target];
    protected.extend(exe.as_deref());
    if let Some(rel) = relocated {
        protected.push(rel.path.as_path());
    }
    let opts = relocation::PruneOptions::for_platform(&protected);
    let report = relocation::prune_generations(&root, &opts);
    if report.aborted_unreadable_pointer {
        tracing::warn!(
            root = %root.display(),
            "update: skipped pruning relocated binaries because active binary pointer was unreadable"
        );
        return;
    }
    for path in &report.removed_files {
        tracing::info!(path = %path.display(), "update: pruned obsolete relocated binary");
    }
    for path in &report.skipped_busy {
        tracing::info!(path = %path.display(), "update: kept still-busy relocated binary during pruning");
    }
}

/// After a successful activation: the release kept for it goes, and old versions and stale staging
/// folders are collected ([activation::collect_garbage]). Answers what a person should know about it.
fn collect_versions(
    options: &Options,
    bin: &Path,
    version: &str,
    target: &Path,
    previous: Option<&activation::LauncherSnapshot>,
    relocated: Option<&relocation::RelocatedBinary>,
) -> Option<String> {
    prune_relocated_versions(&options.prefix, target, relocated);
    let kept = activation::kept_dir(&options.prefix, version);
    if options
        .archive
        .as_deref()
        .and_then(Path::parent)
        .is_some_and(|dir| dir == kept)
    {
        let _ = fs::remove_dir_all(&kept);
    }
    let versions = options.prefix.join("versions");
    let exe = std::env::current_exe().ok();
    let mut paths: Vec<&Path> = vec![target];
    paths.extend(exe.as_deref());
    #[cfg(windows)]
    let definitions = old_versions::texts(&versions, old_versions::tasks());
    #[cfg(not(windows))]
    let Some(definitions) = activation::service_definition_texts().map(Ok) else {
        tracing::info!(
            "update: kept every old version: the service definitions could not all be read"
        );
        return None;
    };
    let (removed, note) = collect_old(&versions, bin, previous, &paths, definitions);
    for removed in removed {
        tracing::info!(path = %removed.display(), "update: removed an old version or staging folder");
    }
    note
}

/// Answers the folders it removed and, on Windows, a sentence when one stayed that nothing names. That belongs in the answer of
/// the update, which is all that a person or the log of an automatic update gets.
pub(super) fn collect_old(
    versions: &Path,
    bin: &Path,
    previous: Option<&activation::LauncherSnapshot>,
    paths: &[&Path],
    definitions: Result<Vec<String>, String>,
) -> (Vec<PathBuf>, Option<String>) {
    let definitions = match definitions {
        Ok(definitions) => definitions,
        Err(why) => {
            return (
                Vec::new(),
                Some(format!("No old version was removed: {why}.")),
            );
        }
    };
    let protected = activation::Protected::gather(versions, bin, previous, paths, &definitions);
    let now = std::time::SystemTime::now();
    let done = activation::collect_garbage(versions, &protected, activation::KEEP_NEWEST, now);
    let note = (done.kept.first().filter(|_| cfg!(windows))).map(|why| match done.kept.len() {
        1 => format!("An old version was kept: {why}."),
        count => format!("{count} old versions were kept, the first because of {why}."),
    });
    (done.removed, note)
}

/// Undoes a launcher switch whose server was not moved onto the new version, and says so.
fn undo(activation: activation::Activation, why: String) -> String {
    match activation.roll_back() {
        Ok(()) => format!("{why} The launchers were switched back to the previous version."),
        Err(e) => format!("{why} {e}"),
    }
}

/// Switches launchers and, when approved, the running service onto `target` (`version`).
fn activate(
    options: &Options,
    bin: &Path,
    version: &str,
    target: &Path,
    previous: &mut Option<activation::LauncherSnapshot>,
    activated: &mut bool,
) -> Result<String, String> {
    let bin = bin.to_path_buf();
    let installed = format!(
        "Installed {version} at {}; launchers unchanged.",
        target.display()
    );
    check_launchers(&options.prefix, &bin).map_err(|e| format!("{installed} {e}"))?;
    let home = crate::config::home_dir();
    let switch = |on_crash, previous: &mut Option<activation::LauncherSnapshot>| {
        let (prefix, home) = (&options.prefix, home.as_deref());
        activation::Activation::switch(prefix, &bin, home, target, on_crash, || {
            switch_launchers(prefix, &bin, target)
        })
        .inspect(|done| *previous = Some(done.previous().clone()))
        .map_err(|e| format!("{installed} Launcher switch did not finish: {e}"))
    };
    let status = crate::service::status_for_update(&options.data_dir, &options.prefix)
        .map_err(|(_, e)| format!("{installed} Service status failed: {e}"))?;
    if status["installed"] != true {
        let server = &status["server"];
        let current = server["version"].as_str().map(str::trim) == Some(version.trim());
        let restarts = restarts_unmanaged(options.restart_unmanaged, &status) && !current;
        // Before the launchers switch (#4763): a server this updater would start must not die
        // with it, else nothing is changed.
        let exe = target.join(if cfg!(windows) {
            "goat2-host.exe"
        } else {
            "goat2-host"
        });
        if restarts {
            crate::service::windows_detached::server_start_preflight(&exe)
                .map_err(|e| format!("{installed} Not restarting the running server: {e}."))?;
        }
        // Until the server runs the new version, a crash or a failed restart brings the previous
        // launchers back (#4768).
        let mut switched = switch(activation::OnCrash::Restore, previous)?;
        if restarts {
            if let Err(e) = commit_to_restart(options, now_unix_ms()) {
                return Err(undo(switched, format!("{installed} {e}")));
            }
            let Some(pid) = server["pid"]
                .as_u64()
                .and_then(|pid| u32::try_from(pid).ok())
            else {
                return Err(undo(
                    switched,
                    format!("{installed} The running server has no pid."),
                ));
            };
            let live = LiveUnmanaged {
                exe: exe.clone(),
                data_dir: options.data_dir.clone(),
                port: crate::host_process::read_host_json(&options.data_dir.join("host.json"))
                    .map(|record| record.port),
            };
            let previous_exe = std::env::current_exe().ok();
            // The old server may be stopped and the new one started from here: a crash now must not
            // put the old launchers back under a new server (the explicit roll back below still does
            // when the restart fails).
            if let Err(e) = switched.now_complete_on_crash() {
                return Err(undo(switched, format!("{installed} {e}")));
            }
            if let Err(e) = restart_unmanaged_with(
                &live,
                pid,
                &exe,
                previous_exe.as_deref(),
                version,
                UNMANAGED_COME_BACK,
                options.interrupt_running,
            ) {
                return Err(undo(
                    switched,
                    format!("Installed {version} at {}. {e}", target.display()),
                ));
            }
            switched.commit();
            *activated = true;
            return Ok(format!(
                "Installed {version} at {}; launchers updated; restarted the running server (no service manager).",
                target.display()
            ));
        }
        switched.commit();
        *activated = true;
        return Ok(format!(
            "Installed {version} at {}; launchers updated. No service is installed for this data directory.{}",
            target.display(),
            still_running(server, version)
        ));
    }
    if service_is_current(&status, &options.prefix, target, version) {
        switch(activation::OnCrash::Complete, previous)?.commit();
        *activated = true;
        return Ok(format!(
            "Installed {version} at {}; service already current; launchers updated.",
            target.display()
        ));
    }
    let old = status["server"]["version"]
        .as_str()
        .unwrap_or("its previous version");
    let running = status["running"] == true;
    let state = if running {
        format!("service still runs {old}")
    } else {
        "service is not running".to_owned()
    };
    let pending = format!(
        "{installed} Pending: {state}; run 'goat2-host update --yes' with the same archive or 'goat2-host service install' with the new binary."
    );
    if !running && status["server"]["running"] == true {
        return Ok(format!(
            "{pending} Another host is running for this data directory."
        ));
    }
    use std::io::IsTerminal;
    let exe = target.join(if cfg!(windows) {
        "goat2-host.exe"
    } else {
        "goat2-host"
    });
    if options.yes {
        commit_to_restart(options, now_unix_ms()).map_err(|e| format!("{pending} {e}"))?;
    }
    // Warnings the service update reports (a replaced copy not kept, an earlier interrupted
    // update settled) reach the caller with the result.
    let mut warnings = String::new();
    let restarted = restart_if_approved(
        options.yes,
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        || {
            let count = if running {
                crate::host_process::service_busy_threads(&options.data_dir)
                    .map_err(|e| format!("{pending} Could not check activity: {e}"))?
            } else {
                0
            };
            print!(
                "{count} runs would be interrupted, along with terminals and clients. Restart now? [y/N] "
            );
            io::stdout().flush().map_err(|e| e.to_string())?;
            let mut answer = String::new();
            io::stdin()
                .read_line(&mut answer)
                .map_err(|e| e.to_string())?;
            Ok(matches!(
                answer.trim().to_ascii_lowercase().as_str(),
                "y" | "yes"
            ))
        },
        || {
            let mut update = || {
                crate::service::update(&options.data_dir, &options.prefix, &exe, version)
                    .map(|report| {
                        for warning in report["warnings"].as_array().into_iter().flatten() {
                            if let Some(text) = warning.as_str() {
                                warnings.push_str(&format!(" Warning: {text}."));
                            }
                        }
                    })
                    .map_err(|(_, e)| format!("{installed} Service update failed: {e}"))
            };
            // The restarted host checks its Pen node at once and points the Pen unit at
            // ~/.local/bin/goat2-pen only when that link already names this version (#4766):
            // launchers move first, and back when the service update fails. The activation
            // journal (#4768) covers a crash in between: the previous launchers come back until
            // the service restart begins, the new ones stay from then on.
            #[cfg(unix)]
            {
                let switched = std::cell::RefCell::new(None);
                let result = switch_then_update(
                    &bin,
                    || {
                        *switched.borrow_mut() =
                            Some(switch(activation::OnCrash::Restore, &mut *previous)?);
                        Ok(())
                    },
                    || {
                        if let Some(done) = switched.borrow_mut().as_mut() {
                            done.now_complete_on_crash()
                                .map_err(|e| format!("{installed} {e}"))?;
                        }
                        update()
                    },
                );
                match (result, switched.into_inner()) {
                    (Ok(()), Some(done)) => {
                        done.commit();
                        Ok(())
                    }
                    // switch_then_update put the launchers back; this clears the journal.
                    (Err(e), Some(done)) => Err(match done.roll_back() {
                        Ok(()) => e,
                        Err(r) => format!("{e} {r}"),
                    }),
                    (result, None) => result,
                }
            }
            #[cfg(not(unix))]
            update()
        },
    )?;
    if !restarted {
        return Ok(pending);
    }
    #[cfg(not(unix))]
    switch(activation::OnCrash::Complete, previous)
        .map_err(|e| format!("Service restarted on {version}.{warnings} {e}"))?
        .commit();
    *activated = true;
    Ok(format!(
        "Installed {version} at {}; service restarted and launchers updated.{warnings}",
        target.display()
    ))
}

/// What to add when the update left a server of another version running: "installed" alone reads as if that
/// server were updated too.
pub(super) fn still_running(server: &serde_json::Value, version: &str) -> String {
    match server["version"].as_str() {
        Some(now) if server["running"] == true && now.trim() == version.trim() => {
            format!(" The running server is already {version}.")
        }
        Some(old)
            if server["running"] == true
                && old.trim() != version.trim()
                && (server["owner"] == "app" || app_owned(server)) =>
        {
            format!(
                " The running server is still {old}: the GOAT app runs it and updates it with itself."
            )
        }
        Some(old) if server["running"] == true && old.trim() != version.trim() => format!(
            " The running server is still {old}; run 'goat2 host restart' to move it to {version}."
        ),
        _ => String::new(),
    }
}

/// Whether the GOAT app owns the server a status names, also while that server runs on without the app ("Keep
/// Running in Background" changes `owner` to `service` and keeps `ownerId`). The app replaces it with the server it
/// ships; one started from here has no owner id, so the app could not take it over again.
fn app_owned(server: &serde_json::Value) -> bool {
    server["ownerId"].as_str().is_some_and(|id| !id.is_empty())
}

/// Whether an update may restart the server status ([crate::service::status_for_update]) names: one that runs
/// without a service manager and without the GOAT app, when the caller allows it.
#[must_use]
pub fn restarts_unmanaged(allowed: bool, status: &serde_json::Value) -> bool {
    let server = &status["server"];
    allowed && server["running"] == true && server["owner"] == "service" && !app_owned(server)
}

pub(super) fn service_is_current(
    status: &serde_json::Value,
    prefix: &Path,
    target: &Path,
    version: &str,
) -> bool {
    if status["running"] != true || status["server"]["version"].as_str() != Some(version) {
        return false;
    }
    let Some(registered) = status["registeredExe"].as_str() else {
        return false;
    };
    // A macOS service runs from its stable copy (service/stable_install.rs): current when that copy
    // holds this version.
    #[cfg(unix)]
    if fs::canonicalize(registered).is_ok_and(|p| p == Path::new(registered))
        && crate::service::stable_install::version_at(prefix, Path::new(registered)).as_deref()
            == Some(version)
    {
        return true;
    }
    #[cfg(not(unix))]
    let _ = prefix;
    // A Windows task on its stable path names the version folder it starts in versionExe
    // (service/windows_stable.rs).
    let registered = status["versionExe"].as_str().unwrap_or(registered);
    let host = target.join(if cfg!(windows) {
        "goat2-host.exe"
    } else {
        "goat2-host"
    });
    // Windows canonical paths are verbatim (\\?\C:\...) while task commands are plain: compare
    // both in their plain form (an identity on Unix).
    let plain = crate::service::task::plain_windows_path;
    match (fs::canonicalize(registered), fs::canonicalize(host)) {
        (Ok(a), Ok(b)) => a == b && plain(Path::new(registered)) == plain(&a),
        _ => false,
    }
}

pub(super) fn restart_if_approved(
    yes: bool,
    terminal: bool,
    ask: impl FnOnce() -> Result<bool, String>,
    restart: impl FnOnce() -> Result<(), String>,
) -> Result<bool, String> {
    if yes || (terminal && ask()?) {
        restart()?;
        Ok(true)
    } else {
        Ok(false)
    }
}

/// Switches the launchers in `bin`, then runs `update` (the service update and restart); when the
/// switch (part way) or the update fails the launcher links are put back as they were, so they keep
/// naming the version the service still runs. A switch that fails stops before the update.
#[cfg(unix)]
pub(super) fn switch_then_update(
    bin: &Path,
    switch: impl FnOnce() -> Result<(), String>,
    update: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let before: Vec<(PathBuf, Option<PathBuf>)> =
        ["goat2-host", "goat2", "goat2-pen", "goat2-pen-rust"]
            .iter()
            .map(|name| {
                let path = bin.join(name);
                let target = fs::read_link(&path).ok();
                (path, target)
            })
            .collect();
    let result = switch().and_then(|()| update());
    if result.is_err() {
        for (path, target) in &before {
            let put_back = match target {
                Some(target) => {
                    let staged = bin.join(format!(".goat2-link.{}", uuid::Uuid::new_v4().simple()));
                    let done = std::os::unix::fs::symlink(target, &staged)
                        .and_then(|()| fs::rename(&staged, path));
                    let _ = fs::remove_file(&staged);
                    done
                }
                // A link the switch added: only a link is removed.
                None if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) => {
                    fs::remove_file(path)
                }
                None => Ok(()),
            };
            if let Err(e) = put_back {
                return result.map_err(|error| {
                    format!("{error} Launcher {} was not put back: {e}", path.display())
                });
            }
        }
        return result.map_err(|error| format!("{error} Launchers were put back."));
    }
    result
}

pub(super) fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Past `not_after_ms` an update never begins stopping or restarting a server.
pub(super) fn refuse_past_deadline(not_after_ms: Option<u64>, now_ms: u64) -> Result<(), String> {
    match not_after_ms {
        Some(deadline) if now_ms > deadline => Err(
            "The automatic update ran past its deadline; the server was not restarted.".to_owned(),
        ),
        _ => Ok(()),
    }
}

/// The last step before an update may stop or restart a server: refused past its deadline, then
/// committed to its fence when it has one (the host may have revoked it first: then nothing is
/// stopped or restarted, #4768).
pub(super) fn commit_to_restart(options: &Options, now_ms: u64) -> Result<(), String> {
    refuse_past_deadline(options.not_after_ms, now_ms)?;
    match &options.fence_file {
        Some(fence) => crate::service::updater_fence::commit(fence),
        None => Ok(()),
    }
}

/// The longest `--go-file` makes an update wait: a host that never writes it (it stopped or crashed)
/// has nothing left to answer, so the update goes on.
pub const GO_FILE_MAX_WAIT: std::time::Duration = std::time::Duration::from_secs(120);

/// Waits (with `sleep`) until `go()` holds, at most [GO_FILE_MAX_WAIT]; true when it did.
pub(super) fn wait_for_go(
    go: impl Fn() -> bool,
    mut sleep: impl FnMut(std::time::Duration),
) -> bool {
    let step = std::time::Duration::from_millis(250);
    let mut waited = std::time::Duration::ZERO;
    loop {
        if go() {
            return true;
        }
        if waited >= GO_FILE_MAX_WAIT {
            return false;
        }
        sleep(step);
        waited += step;
    }
}

/// How long a restarted server without a service manager has to answer on its new version.
pub const UNMANAGED_COME_BACK: std::time::Duration = std::time::Duration::from_secs(90);

/// How long a server whose stop was not confirmed may still take to end: it closes its engines, Pen and computer use
/// one after the other.
const UNMANAGED_STOP_ENDS: std::time::Duration = std::time::Duration::from_secs(180);
/// How many looks in a row must find that server not stopping: a busy one can take up a stop it already got later.
const UNMANAGED_STOP_REFUSED: u32 = 5;

/// What became of a server whose stop reported an error ([UnmanagedHost::after_failed_stop]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailedStop {
    /// It runs on and is not stopping: nothing changed.
    Running,
    /// It is stopping, or does not say.
    Ending,
    /// No server holds the data folder.
    Gone,
}

/// What restarting a service-owned server that no service manager runs needs; tests fake it.
pub trait UnmanagedHost {
    /// Whether a server [UnmanagedHost::start] starts outlives this process; checked before
    /// anything is stopped (#4763). Fakes accept.
    fn preflight(&self) -> Result<(), String> {
        Ok(())
    }
    /// Threads with work on the running server, from its own authenticated lifecycle answer.
    fn busy_threads(&self) -> Result<u64, String>;
    /// Stops the server this data dir records as `pid`, through its authenticated stop path.
    fn stop(&self, pid: u32) -> Result<(), String>;
    /// Where the server `pid` is after [UnmanagedHost::stop] failed: it may have accepted the stop and end later.
    fn after_failed_stop(&self, pid: u32) -> FailedStop;
    /// Starts `exe serve` for this data dir, detached from this process.
    fn start(&self, exe: &Path) -> Result<(), String>;
    /// The version of the service-owned server answering for this data dir now, if one does.
    fn running_version(&self) -> Option<String>;
    fn pause(&self, wait: std::time::Duration);
}

/// Stops the running server and starts `exe` (already published at `version`) in its place, then
/// waits until a server answers on `version`. The server is stopped only while it reports no
/// working thread (the automatic round also holds admission until this updater ends; GOAT 1
/// rechecks idle under its drain, sshRuntimeAutoUpdate.ts:667-700). A keepalive loop that starts
/// the switched launcher first is fine: one server holds a data dir, and the other start exits. A
/// new version that cannot start or never answers gets the previous binary started again, so the
/// machine is not left without a server.
pub fn restart_unmanaged(
    host: &dyn UnmanagedHost,
    pid: u32,
    exe: &Path,
    previous: Option<&Path>,
    version: &str,
    wait: std::time::Duration,
) -> Result<(), String> {
    restart_unmanaged_with(host, pid, exe, previous, version, wait, false)
}

/// [restart_unmanaged]; with `interrupt_running` (a person's "Force update now", #4750) the server
/// is stopped even while threads are working on it.
pub fn restart_unmanaged_with(
    host: &dyn UnmanagedHost,
    pid: u32,
    exe: &Path,
    previous: Option<&Path>,
    version: &str,
    wait: std::time::Duration,
    interrupt_running: bool,
) -> Result<(), String> {
    let on = |host: &dyn UnmanagedHost, version: &str| {
        host.running_version().as_deref().map(str::trim) == Some(version.trim())
    };
    let wait_for = |host: &dyn UnmanagedHost, version: &str, wait: std::time::Duration| {
        let step = std::time::Duration::from_millis(500);
        let mut waited = std::time::Duration::ZERO;
        loop {
            if on(host, version) {
                return true;
            }
            if waited >= wait {
                return false;
            }
            host.pause(step);
            waited += step;
        }
    };
    // Already there. Stopping it could not be told from its replacement: both answer on this version.
    if on(host, version) {
        return Ok(());
    }
    // A server started here must outlive this updater; refused before the old one stops (#4763).
    host.preflight()
        .map_err(|e| format!("Not restarting the running server: {e}."))?;
    match host.busy_threads() {
        _ if interrupt_running => {}
        Ok(0) => {}
        Ok(n) => {
            return Err(format!(
                "Not restarting the running server: {n} thread{} working.",
                if n == 1 { " is" } else { "s are" }
            ));
        }
        Err(e) => return Err(format!("Not restarting the running server: {e}.")),
    }
    if let Err(e) = host.stop(pid) {
        // An error is no proof that it runs on: a slow shutdown and a lost answer read the same. Leaving now would
        // leave nobody to start the next server once it ends.
        let step = std::time::Duration::from_secs(2);
        let mut waited = std::time::Duration::ZERO;
        let mut not_stopping = 0;
        while !on(host, version) {
            not_stopping = match host.after_failed_stop(pid) {
                FailedStop::Gone => break,
                FailedStop::Ending => 0,
                FailedStop::Running => not_stopping + 1,
            };
            if not_stopping >= UNMANAGED_STOP_REFUSED || waited >= UNMANAGED_STOP_ENDS {
                return Err(format!("Could not stop the running server: {e}"));
            }
            host.pause(step);
            waited += step;
        }
    }
    let started = if on(host, version) {
        Ok(())
    } else {
        host.start(exe)
    };
    if started.is_ok() && wait_for(host, version, wait) {
        return Ok(());
    }
    let why = match started {
        Err(e) => format!("could not start {version}: {e}"),
        Ok(()) => format!(
            "the server did not answer on {version} within {} s",
            wait.as_secs()
        ),
    };
    let fallback = match previous {
        Some(previous) if host.running_version().is_none() => match host.start(previous) {
            Ok(()) => {
                let step = std::time::Duration::from_millis(500);
                let mut waited = std::time::Duration::ZERO;
                while host.running_version().is_none() && waited < wait {
                    host.pause(step);
                    waited += step;
                }
                if host.running_version().is_some() {
                    " The previous binary was started again."
                } else {
                    " The previous binary was started again but does not answer either."
                }
            }
            Err(_) => " Starting the previous binary failed too.",
        },
        _ => "",
    };
    Err(format!("Stopped the old server but {why}.{fallback}"))
}

/// A server [spawn_server] started.
pub(crate) enum SpawnedServer {
    Child(std::process::Child),
    /// The one-shot Windows task that runs it ([crate::service::windows_detached::start_server_task]).
    Task(String),
}

impl SpawnedServer {
    /// Its process, where this process started it.
    pub(crate) fn pid(&self) -> Option<u32> {
        match self {
            Self::Child(child) => Some(child.id()),
            Self::Task(_) => None,
        }
    }

    /// How it ended, once it did.
    pub(crate) fn ended(&mut self) -> Option<String> {
        use crate::service::windows_detached::{TaskEnd, task_end};
        match self {
            Self::Child(child) => child
                .try_wait()
                .ok()
                .flatten()
                .map(|status| status.to_string()),
            Self::Task(name) => matches!(
                task_end(&crate::service::task::ProcessRunner, name),
                Ok(TaskEnd::Ended | TaskEnd::Absent)
            )
            .then(|| format!("task {name}")),
        }
    }
}

/// Starts `exe serve` for `data_dir`, detached from this process, its output appended to `service.log`. With
/// `scrub` it gets none of the host identity variables this process may have inherited. Where a Windows job
/// keeps every process started from here, it runs as a one-shot task instead (#5892).
pub(crate) fn spawn_server(
    exe: &Path,
    data_dir: &Path,
    port: Option<u16>,
    scrub: bool,
) -> Result<SpawnedServer, String> {
    use crate::service::windows_detached as detached;
    use std::process::{Command, Stdio};
    let log = data_dir.join("service.log");
    if detached::breakaway_preflight().is_err() {
        let runner = crate::service::task::ProcessRunner;
        let pause = std::time::Duration::from_secs(2);
        return detached::start_server_task(&runner, exe, data_dir, port, &log, pause)
            .map(|task| SpawnedServer::Task(task.name))
            .map_err(|e| format!("could not start {}: {e}", exe.display()));
    }
    let out = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
        .map_err(|e| format!("cannot open {}: {e}", log.display()))?;
    let err = out.try_clone().map_err(|e| e.to_string())?;
    let mut cmd = Command::new(exe);
    cmd.arg("serve").arg("--data-dir").arg(data_dir);
    if let Some(port) = port {
        cmd.arg("--port").arg(port.to_string());
    }
    if scrub {
        goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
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
        // Its own process group: it outlives this process and any group the old server left behind.
        cmd.process_group(0);
    }
    // Only the spawn runs under the spawn lock (goat2_engine_api::spawn_guard). On Windows it leaves
    // this process's Job Object when the job allows it (see
    // crate::service::windows_detached::spawn_with_breakaway_fallback).
    #[cfg(windows)]
    let spawned = detached::spawn_detached_checked(&mut cmd);
    #[cfg(not(windows))]
    let spawned = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn());
    spawned
        .map(SpawnedServer::Child)
        .map_err(|e| format!("could not start {}: {e}", exe.display()))
}

pub(super) struct LiveUnmanaged {
    /// The new version's program.
    exe: PathBuf,
    data_dir: PathBuf,
    port: Option<u16>,
}

impl UnmanagedHost for LiveUnmanaged {
    fn preflight(&self) -> Result<(), String> {
        crate::service::windows_detached::server_start_preflight(&self.exe)
    }
    fn busy_threads(&self) -> Result<u64, String> {
        crate::host_process::service_busy_threads(&self.data_dir)
    }

    fn stop(&self, pid: u32) -> Result<(), String> {
        crate::host_process::request_stop_expecting(
            &self.data_dir,
            pid,
            std::time::Duration::from_secs(30),
        )
        .map(|_| ())
    }

    fn after_failed_stop(&self, pid: u32) -> FailedStop {
        if crate::host_process::ensure_host_absent(&self.data_dir).is_ok() {
            return FailedStop::Gone;
        }
        let two = std::time::Duration::from_secs(2);
        let same = crate::host_process::read_host_json(&self.data_dir.join("host.json"))
            .is_none_or(|record| record.pid == pid);
        let runs_on = if same {
            crate::host_process::service_stopping(&self.data_dir, pid, two) == Ok(false)
        } else {
            // Another server took the folder.
            self.running_version().is_some()
        };
        if runs_on {
            FailedStop::Running
        } else {
            FailedStop::Ending
        }
    }

    fn start(&self, exe: &Path) -> Result<(), String> {
        spawn_server(exe, &self.data_dir, self.port, false).map(|_| ())
    }

    fn running_version(&self) -> Option<String> {
        let host =
            crate::host_process::service_host(&self.data_dir, std::time::Duration::from_secs(2));
        (host["running"] == true && host["owner"] == "service")
            .then(|| host["version"].as_str().map(str::to_owned))
            .flatten()
    }

    fn pause(&self, wait: std::time::Duration) {
        std::thread::sleep(wait);
    }
}

#[cfg(all(test, unix))]
mod switch_order_tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn links(bin: &Path) -> Vec<(String, Option<PathBuf>)> {
        ["goat2-host", "goat2", "goat2-pen"]
            .iter()
            .map(|n| (n.to_string(), fs::read_link(bin.join(n)).ok()))
            .collect()
    }

    /// #4766: launchers move before the service restarts (the new host must see
    /// ~/.local/bin/goat2-pen on its version), and move back when the service update fails.
    #[test]
    fn launchers_switch_before_the_update_and_back_when_it_fails() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        fs::create_dir(&bin).unwrap();
        let (v1, v2) = (dir.path().join("v1"), dir.path().join("v2"));
        symlink(v1.join("goat2-host"), bin.join("goat2-host")).unwrap();
        symlink(v1.join("goat2-host"), bin.join("goat2")).unwrap();
        let before = links(&bin);
        let switch = || {
            for (name, file) in [
                ("goat2-host", "goat2-host"),
                ("goat2", "goat2-host"),
                ("goat2-pen", "goat2-pen"),
            ] {
                let staged = bin.join(".s");
                symlink(v2.join(file), &staged).map_err(|e| e.to_string())?;
                fs::rename(&staged, bin.join(name)).map_err(|e| e.to_string())?;
            }
            Ok(())
        };

        let seen = std::cell::RefCell::new(None);
        let ok = switch_then_update(&bin, switch, || {
            *seen.borrow_mut() = fs::read_link(bin.join("goat2-pen")).ok();
            Ok(())
        });
        assert_eq!(ok, Ok(()));
        assert_eq!(
            seen.borrow().as_deref(),
            Some(v2.join("goat2-pen").as_path())
        );
        assert_eq!(
            fs::read_link(bin.join("goat2")).unwrap(),
            v2.join("goat2-host")
        );

        // Back to v1, then a failed update puts every link back (an added one goes).
        fs::remove_file(bin.join("goat2-pen")).unwrap();
        symlink(v1.join("goat2-host"), bin.join(".s")).unwrap();
        fs::rename(bin.join(".s"), bin.join("goat2-host")).unwrap();
        symlink(v1.join("goat2-host"), bin.join(".s")).unwrap();
        fs::rename(bin.join(".s"), bin.join("goat2")).unwrap();
        let failed = switch_then_update(&bin, switch, || Err("Service update failed: x".into()));
        assert!(failed.unwrap_err().contains("Launchers were put back"));
        assert_eq!(links(&bin), before);

        // A switch that fails part way never runs the update and puts back what it moved.
        let ran = std::cell::Cell::new(false);
        let refused = switch_then_update(
            &bin,
            || {
                symlink(v2.join("goat2-host"), bin.join(".s")).unwrap();
                fs::rename(bin.join(".s"), bin.join("goat2-host")).unwrap();
                Err("another launcher".into())
            },
            || {
                ran.set(true);
                Ok(())
            },
        );
        assert!(refused.unwrap_err().contains("Launchers were put back"));
        assert!(!ran.get());
        assert_eq!(links(&bin), before);
    }
}
