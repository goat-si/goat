//! Host half of automatic updates (S2 runtimes, S3 this machine's GOAT 2 server): one round per
//! wake, following [goat2_fleet::auto_update]. Each host updates only itself: provider CLIs and
//! OpenCodex through [FleetUpdater::apply] (the same path as the Update dialog), its own server
//! through a detached replacement that outlives the restart it causes. The round's outcome is kept
//! in `<dataDir>/auto-update.json` (GOAT 1's last-replacement record), so a restart on a new
//! server version confirms or fails that replacement on the next round.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::fleet_update::{
    FleetApplyItemStatus, FleetAutoUpdateOutcome, FleetAutoUpdateState, FleetRuntimeKind,
    FleetServerKind, FleetUpdateCheckResult, OpenCodexRole,
};
use goat2_fleet::auto_update::{
    self as policy, Candidate, Held, HomeView, ItemKind, Memory, Role, Switches, Wait,
};
use serde::{Deserialize, Serialize};

use super::fleet_updater::{FleetUpdater, SILENT_OPENCODEX};
use super::updater_fence::{Containment, containment, unix_ms_now};

/// A round's updates may run this long before the round reports them failed and backs off.
pub const ROUND_APPLY_DEADLINE: Duration = Duration::from_secs(15 * 60);
/// A started server replacement that has not come back on its version by then failed.
pub const SERVER_CONFIRM_MS: u64 = 20 * 60 * 1000;

/// What the runner needs from its host; the real host and tests implement it.
#[async_trait::async_trait]
pub trait AutoUpdateHost: Send + Sync + 'static {
    /// Threads with work on this machine (a run, queued input or a live subagent); None when the
    /// host cannot tell, which counts as busy.
    fn busy_threads(&self) -> Option<u32>;
    /// This machine's own switches.
    fn switches(&self) -> Switches;
    /// The switches the Home (by fleet target id) publishes in its host status, read live over
    /// Pen; None when it cannot be read now.
    async fn home_switches(&self, home_target_id: &str) -> Option<Switches>;
    /// Whether this host may replace its own server: it runs as the background service. A
    /// desktop app's host is updated by the app.
    fn replaces_own_server(&self) -> bool;
    /// Starts replacing this machine's server with `version`, detached from this process, with
    /// [UPDATER_DEADLINE] as its deadline, and returns how to watch and end that updater. With
    /// `stop_work_until` (unix ms, the update window's end) it stops running threads, and never
    /// starts to after that time.
    fn start_server_replacement(
        &self,
        version: &str,
        stop_work_until: Option<u64>,
    ) -> Result<UpdaterWatch, String>;
    /// When the update window this machine's owner opted into ends (unix ms), while it is open
    /// (#7237). None: updates wait until no thread works.
    fn update_window_end(&self) -> Option<u64> {
        None
    }
    /// Closes admission of new runs whatever runs now ([AutoUpdateHost::update_window_end]).
    fn hold_new_work_now(&self) -> Option<Box<dyn Send + Sync>> {
        None
    }
    /// True once this host is stopping (a stop was accepted): it refuses new runs and will exit.
    fn stopping(&self) -> bool;
    fn now_ms(&self) -> u64;
    /// Closes admission of new runs, then answers the hold only when no thread works under it
    /// (GOAT 1 closes admission and rechecks idle before a replacement,
    /// sshRuntimeAutoUpdate.ts:669-685). Dropping the hold reopens admission.
    fn hold_new_work(&self) -> Option<Box<dyn Send + Sync>>;
    /// Threads working on another fleet machine (by target id), from its host status read live
    /// over Pen; None when it cannot be read now.
    async fn machine_busy(&self, target_id: &str) -> Option<u32>;
    /// This machine's provider instances; None when they cannot be read now. Runtimes no turned-on,
    /// signed-in provider runs are left out of automatic updates.
    fn providers(&self) -> Option<Vec<super::runtime_providers::ProviderUse>> {
        None
    }
}

/// A detached server updater this host started.
pub struct UpdaterWatch {
    /// Resolves (Ok) once the updater can no longer stop this server: it ended (its process exited,
    /// its systemd unit or task is no longer active) or its fence was revoked
    /// ([super::updater_fence::watch]). A lost watcher drops its sender (Err), which never counts as
    /// an end.
    pub done: tokio::sync::oneshot::Receiver<()>,
    /// The wall-clock bound (unix ms): past it the host stops waiting for this updater, whatever
    /// the watcher said (its deadline plus [super::updater_fence::UPDATER_GRACE]).
    pub release_after_ms: u64,
}

/// After this long the detached updater never begins stopping or restarting a server
/// (`goat2-host update --not-after-ms`); it may still stage and switch launchers. GOAT 1 bounds its
/// detached replacement script too (sshRuntimeAutoUpdate.ts:51-53). It is the updater's own
/// bound: the host never ends the updater by force (a forced end after the updater stopped this
/// server could leave the machine with none, GOAT 1 kills only before its drain,
/// sshRuntimeAutoUpdate.ts:286-288,322-325).
pub const UPDATER_DEADLINE: Duration = Duration::from_secs(45 * 60);
/// How long a round waits for this machine's own check to finish (FleetUpdater answers after a
/// 15 s soft budget with `checkingMore`; the probe goes on and a later call joins it).
pub const LOCAL_CHECK_PATIENCE: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PendingServer {
    id: String,
    from: Option<String>,
    to: String,
    started_ms: u64,
    /// The end of the update window it may stop running threads in.
    #[serde(default)]
    until_ms: Option<u64>,
}

/// `<dataDir>/auto-update.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    #[serde(default)]
    failures: BTreeMap<String, u32>,
    #[serde(default)]
    not_before_ms: u64,
    #[serde(default)]
    pending_server: Option<PendingServer>,
    #[serde(default)]
    last: Option<FleetAutoUpdateState>,
    /// What the last failed round said, shown while it backs off.
    #[serde(default)]
    last_failure: Option<String>,
    /// When the release feeds were last read for this machine.
    #[serde(default)]
    last_check_ms: u64,
    /// This Child's OpenCodex Home, as the last whole-fleet check found it.
    #[serde(default)]
    home: Option<HomeRef>,
    /// The GOAT 2 server release the last full check saw in this machine's release feed. A quiet
    /// round reads only the feed and ends the quiet when it names another release.
    #[serde(default)]
    server_feed: Option<String>,
    /// Since when this Child's server has waited for its Home's server to take a release (#4768).
    #[serde(default)]
    home_server_wait: Option<HomeServerWait>,
    /// Why a target was left to a person at once (`<id>@<to version>` -> what to do): a failure no
    /// retry can fix (runtime_update_failure). Kept while that target stays given up.
    #[serde(default)]
    gave_up_reasons: BTreeMap<String, String>,
    /// The server target whose update may have stopped running threads: it never does so again.
    #[serde(default)]
    interrupted: Option<String>,
    /// This process started the pending server update. While it still runs nothing was stopped.
    #[serde(skip)]
    started_here: bool,
}

/// Each checked machine's automatic-update state: `own` for this one, the others' from the host status they last
/// published over Pen (`published`, by target id).
pub fn fleet_states(
    check: &goat2_contracts::FleetUpdateCheckResult,
    own: Option<FleetAutoUpdateState>,
    published: impl Fn(&str) -> Option<FleetAutoUpdateState>,
) -> Vec<goat2_contracts::FleetMachineAutoUpdate> {
    let row = |host: &str, state| goat2_contracts::FleetMachineAutoUpdate {
        host: host.to_owned(),
        state,
    };
    let mut out: Vec<_> = own.map(|state| row("local", state)).into_iter().collect();
    let mut seen = std::collections::BTreeSet::from(["local"]);
    let runtimes = check.runtimes.iter().map(|r| {
        let target = r.id.strip_suffix(&format!(":{}", r.runtime));
        (r.host.as_str(), target)
    });
    let servers = check.app_and_servers.iter().map(|s| {
        let target = s.id.strip_suffix(":server");
        (
            s.host.as_str(),
            target.or_else(|| s.id.strip_suffix(":desktop")),
        )
    });
    for (host, target) in runtimes.chain(servers) {
        let Some(target) = target else { continue };
        if seen.insert(host)
            && let Some(state) = published(target)
        {
            out.push(row(host, state));
        }
    }
    out
}

/// When `window` ends (unix ms) if `now_ms` is inside it, in this machine's local time.
#[must_use]
pub fn window_end(
    window: Option<goat2_contracts::AutomaticUpdateWindow>,
    now_ms: u64,
) -> Option<u64> {
    use chrono::{TimeZone, Timelike};
    let now = chrono::Local
        .timestamp_millis_opt(i64::try_from(now_ms).ok()?)
        .single()?;
    let left = window?.minutes_left(u16::try_from(now.hour() * 60 + now.minute()).ok()?)?;
    let into_minute = u64::from(now.second()) * 1000 + now_ms % 1000;
    Some(now_ms + u64::from(left) * 60_000 - into_minute)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HomeServerWait {
    to: String,
    since_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HomeRef {
    target_id: String,
    label: String,
    found_ms: u64,
}

/// Runs automatic-update rounds for this machine.
pub struct AutoUpdateRunner {
    updater: Arc<FleetUpdater>,
    host: Arc<dyn AutoUpdateHost>,
    path: Option<PathBuf>,
    record: Mutex<Record>,
}

fn state(
    switches: Switches,
    follows_home: Option<String>,
    outcome: FleetAutoUpdateOutcome,
    detail: Option<String>,
    at_ms: u64,
    next_ms: Option<u64>,
) -> FleetAutoUpdateState {
    FleetAutoUpdateState {
        runtimes: switches.runtimes,
        servers: switches.servers,
        follows_home,
        outcome,
        detail,
        at: Some(goat2_host_kit::util::rfc3339_from_ms(at_ms)),
        next_attempt_at: next_ms.map(goat2_host_kit::util::rfc3339_from_ms),
        needs_person: None,
    }
}

fn delta(candidate: &Candidate) -> String {
    match candidate.from_version.as_deref() {
        Some(from) => format!("{} {from} → {}", candidate.label, candidate.to_version),
        None => format!("{} → {}", candidate.label, candidate.to_version),
    }
}

fn runtime_label(runtime: &str) -> String {
    match runtime {
        "opencodex" => "OpenCodex".to_owned(),
        "opencode" => "OpenCode".to_owned(),
        "agy" => "Antigravity".to_owned(),
        "pi" => "Pi".to_owned(),
        other => {
            let mut chars = other.chars();
            chars.next().map_or_else(String::new, |c| {
                c.to_uppercase().chain(chars).collect::<String>()
            })
        }
    }
}

const SERVER_LABEL: &str = "GOAT 2 server";

#[path = "auto_update_runner.rs"]
mod runner;

/// A fleet row's target id: its id without the `:<runtime>` suffix.
fn target_id_of<'a>(id: &'a str, runtime: &str) -> &'a str {
    id.strip_suffix(runtime)
        .and_then(|rest| rest.strip_suffix(':'))
        .unwrap_or(id)
}

/// The server release this machine's own row saw in the release feed.
fn local_server_feed(check: &FleetUpdateCheckResult) -> Option<String> {
    check
        .app_and_servers
        .iter()
        .find(|e| e.host == "local" && e.kind == FleetServerKind::HostServer)
        .and_then(|e| e.available_version.clone())
}

fn local_role(check: &FleetUpdateCheckResult) -> Option<Role> {
    check
        .runtimes
        .iter()
        .find(|e| e.host == "local" && e.kind == FleetRuntimeKind::Opencodex)
        .and_then(|e| e.open_codex_role)
        .map(|role| match role {
            OpenCodexRole::Home => Role::Home,
            OpenCodexRole::Child => Role::Child,
        })
}

/// The OpenCodex Home among the fleet rows: its target id, label and versions.
fn find_home(check: &FleetUpdateCheckResult) -> Option<(String, String, HomeView)> {
    let row = check.runtimes.iter().find(|e| {
        e.host != "local"
            && e.kind == FleetRuntimeKind::Opencodex
            && e.open_codex_role == Some(OpenCodexRole::Home)
    })?;
    let target_id = row
        .id
        .strip_suffix(&format!(":{}", row.runtime))
        .unwrap_or(&row.id)
        .to_owned();
    Some((
        target_id,
        row.machine_label.clone(),
        HomeView {
            opencodex_version: row.current_version.clone(),
            server_version: check
                .app_and_servers
                .iter()
                .find(|e| e.host == row.host && e.kind == FleetServerKind::HostServer)
                .and_then(|e| e.current_version.clone()),
            server_wait_over: false,
        },
    ))
}

fn held_needs(held: &[(Candidate, Held)], reasons: &BTreeMap<String, String>) -> Vec<String> {
    held.iter()
        .filter(|(_, h)| matches!(h, Held::GaveUp { .. }))
        .filter_map(|(c, _)| {
            reasons
                .get(&policy::target_key(c))
                .map(|action| format!("{}: {action}", c.label))
        })
        .collect()
}

fn with_needs(mut result: FleetAutoUpdateState, needs: &[String]) -> FleetAutoUpdateState {
    result.needs_person = (!needs.is_empty()).then(|| needs.join("; "));
    result
}

fn held_state(
    switches: Switches,
    follows_home: Option<String>,
    held: &[(Candidate, Held)],
    reasons: &BTreeMap<String, String>,
    now: u64,
) -> FleetAutoUpdateState {
    let waiting: Vec<String> = held
        .iter()
        .filter(|(_, h)| *h == Held::WaitingForHome)
        .map(|(c, _)| delta(c))
        .collect();
    if let Some((c, _)) = held.iter().find(|(_, h)| *h == Held::RoleUnknown) {
        return state(
            switches,
            follows_home,
            FleetAutoUpdateOutcome::Waiting,
            Some(format!(
                "{}: could not read whether this machine is an OpenCodex Home or Child; update it from the Update dialog",
                delta(c)
            )),
            now,
            Some(now + policy::ACTIVATION_INTERVAL_MS),
        );
    }
    if let Some((c, _)) = held.iter().find(|(_, h)| *h == Held::WaitingForChildren) {
        return state(
            switches,
            follows_home,
            FleetAutoUpdateOutcome::Waiting,
            Some(format!(
                "{}: waiting for its OpenCodex Children to be idle",
                delta(c)
            )),
            now,
            Some(now + policy::ACTIVATION_INTERVAL_MS),
        );
    }
    let given_up: Vec<String> = held
        .iter()
        .filter_map(|(c, h)| match h {
            Held::GaveUp { attempts } if !reasons.contains_key(&policy::target_key(c)) => {
                Some(format!(
                    "{} failed {attempts} times; update it from the Update dialog",
                    delta(c)
                ))
            }
            _ => None,
        })
        .collect();
    if !given_up.is_empty() {
        return state(
            switches,
            follows_home,
            FleetAutoUpdateOutcome::Failed,
            Some(given_up.join("; ")),
            now,
            None,
        );
    }
    if !waiting.is_empty() {
        let home = follows_home
            .clone()
            .unwrap_or_else(|| "its Home".to_owned());
        return state(
            switches,
            follows_home,
            FleetAutoUpdateOutcome::Waiting,
            Some(format!(
                "Waiting for {home} to update first: {}",
                waiting.join(", ")
            )),
            now,
            Some(now + policy::ACTIVATION_INTERVAL_MS),
        );
    }
    if held.iter().any(|(_, h)| *h == Held::SwitchedOff) {
        let off = if switches.runtimes {
            "Automatic server updates are off"
        } else {
            "Automatic runtime updates are off"
        };
        let detail = match &follows_home {
            Some(home) => format!("{off} (following {home})"),
            None => off.to_owned(),
        };
        return state(
            switches,
            follows_home,
            FleetAutoUpdateOutcome::Off,
            Some(detail),
            now,
            None,
        );
    }
    state(
        switches,
        follows_home,
        FleetAutoUpdateOutcome::UpToDate,
        None,
        now,
        None,
    )
}

/// Keeps admission closed (`hold`) while a detached server updater may still stop this server, and
/// never longer than its bound (#4768): it reopens once the watcher says the updater can no longer
/// stop this server (it ended, or its fence was revoked: [super::updater_fence]), or at the latest at
/// [UpdaterWatch::release_after_ms] when the watcher was lost. A host that is stopping keeps it closed
/// until it exits (a stop is final). The updater is never ended by force. GOAT 1 never lets its
/// replacement stop a server with work either (sshRuntimeAutoUpdate.ts:667-700).
pub async fn hold_until_updater_ends(
    watch: UpdaterWatch,
    host: Arc<dyn AutoUpdateHost>,
    hold: Box<dyn Send + Sync>,
) {
    let left = watch.release_after_ms.saturating_sub(host.now_ms());
    let ceiling = tokio::time::Instant::now() + Duration::from_millis(left);
    match tokio::time::timeout_at(ceiling, watch.done).await {
        Ok(Ok(())) => {}
        Ok(Err(_)) => {
            tracing::warn!(
                "auto-update: the server updater's watcher was lost; new runs stay held until its deadline and grace have passed"
            );
            tokio::time::sleep_until(ceiling).await;
        }
        Err(_) => tracing::warn!(
            "auto-update: the server updater's end was not confirmed within its deadline and grace; new runs are admitted again"
        ),
    }
    if host.stopping() {
        // A stop was accepted: this process exits; admission never reopens before that.
        std::mem::forget(hold);
        return;
    }
    drop(hold);
}

/// The command that replaces this machine's server: the running `goat2-host` binary's own
/// `update --yes` (the path `goat2-host update` documents), on this build's release source.
/// `--restart-unmanaged` lets it restart a server no service manager runs (a cloud VM's keepalive
/// loop or a plain `serve`), which would otherwise only get its launcher switched;
/// `--not-after-ms` is its [UPDATER_DEADLINE]. `mldsa65_policy` is the ML-DSA-65 policy this host
/// was asked for (`crate::update::pq::POLICY_ENV`), passed on the command line because a transient
/// systemd unit does not inherit this process's environment: an opt-in `require` must never fall
/// back to the build's `prefer` default in the updater.
#[must_use]
pub fn server_update_argv(
    exe: &std::path::Path,
    data_dir: &std::path::Path,
    version: &str,
    not_after_ms: u64,
    mldsa65_policy: Option<crate::update::pq::Policy>,
    no_delta: bool,
) -> Vec<String> {
    let mut argv = vec![
        exe.to_string_lossy().into_owned(),
        "update".to_owned(),
        "--yes".to_owned(),
        "--restart-unmanaged".to_owned(),
        "--not-after-ms".to_owned(),
        not_after_ms.to_string(),
        "--version".to_owned(),
        version.to_owned(),
        "--data-dir".to_owned(),
        data_dir.to_string_lossy().into_owned(),
    ];
    if let Some(policy) = mldsa65_policy {
        argv.extend(["--mldsa65-policy".to_owned(), policy.as_str().to_owned()]);
    }
    if no_delta {
        argv.push("--no-delta".to_owned());
    }
    argv
}

#[path = "auto_update_detached.rs"]
mod detached;
pub use detached::*;
use detached::{
    bounded_output, confirm_unit_started, placement_here, user_bus_env, with_manager_env,
};

#[cfg(test)]
#[path = "auto_update_tests.rs"]
mod tests;

/// Starts `argv` detached so it outlives a stop of this host's service (#4437, the decommission finalizer):
/// the same placement as the server updater ([updater_placement]): its own transient systemd user unit on Linux
/// when the user manager is reachable, else its own process group where that is safe; on Windows a one-shot
/// task of its own from a host that runs as a scheduled task, else a detached process. Output goes to `log`.
/// Answers where it runs.
pub fn start_detached_command(
    argv: &[String],
    log: &std::path::Path,
    unit_prefix: &str,
) -> Result<String, String> {
    use std::process::{Command, Stdio};
    let Some(program) = argv.first() else {
        return Err("nothing to start".into());
    };
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    // The log can lie in a temporary folder, where agents could put a link in its place, or a pipe that waits for a reader.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(
        &mut options,
        libc::O_NOFOLLOW | libc::O_NONBLOCK,
    );
    let failed = |e: std::io::Error| format!("cannot open {}: {e}", log.display());
    let out = options.open(log).map_err(failed)?;
    if !out.metadata().map_err(failed)?.is_file() {
        return Err(failed(std::io::Error::other("it is not a file")));
    }
    let err = out.try_clone().map_err(|e| e.to_string())?;
    let bus_env = user_bus_env();
    // Where neither leaving the job nor a task is proven, a direct start is still the best chance to finish.
    let placement = placement_here(bus_env.as_ref()).unwrap_or(UpdaterPlacement::ProcessGroup);
    if placement == UpdaterPlacement::Refuse {
        return Err("cannot start a process that outlives this service: no reachable systemd user manager or systemd-run, and a process left in the service would be killed when it stops".into());
    }
    if placement == UpdaterPlacement::TransientTask {
        use super::windows_detached as detached;
        let name =
            detached::transient_task_name(unit_prefix, std::process::id(), unix_ms_now().into());
        let task = detached::start_transient_task(
            &super::task::ProcessRunner,
            argv,
            log,
            unit_prefix,
            &name,
        )
        .map_err(|e| format!("could not start {program}: {e}"))?;
        // Like systemd-run above: an unconfirmed start is reported, never assumed.
        if !task.confirmed {
            return Err(format!(
                "Task Scheduler did not confirm the task {name}; it may still start"
            ));
        }
        return Ok(format!("scheduled task {name}"));
    }
    let in_unit = placement == UpdaterPlacement::TransientUnit;
    let bus_env = bus_env.unwrap_or_default();
    let unit = format!(
        "{unit_prefix}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis())
    );
    let started = if in_unit {
        goat2_engine_api::vault_fence::program::unchangeable("systemd-run")
            .map_err(|e| format!("could not start systemd-run: {e}"))?
    } else {
        program.as_str().into()
    };
    let mut cmd = Command::new(started);
    if in_unit {
        with_manager_env(&mut cmd, &bus_env);
        cmd.args(["--user", "--collect", "--quiet", "--unit"])
            .arg(&unit)
            .arg("--")
            .args(argv);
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
        cmd.process_group(0);
    }
    #[cfg(windows)]
    let spawned = super::windows_detached::spawn_detached(&mut cmd);
    #[cfg(not(windows))]
    let spawned = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn());
    let mut child = spawned.map_err(|e| format!("could not start {program}: {e}"))?;
    if in_unit {
        // systemd-run exits once the manager created the unit; anything else is reported, never assumed.
        let started = confirm_unit_started(&mut child, Duration::from_secs(15), || {});
        if !started {
            return Err(format!("systemd-run did not confirm the unit {unit}"));
        }
        return Ok(format!("systemd unit {unit}"));
    }
    // Reap it from a thread so it never lingers as a zombie of this host.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok("own process group".into())
}

/// A name that cannot start when agents could have changed the program and the Vault fence is on.
fn systemctl() -> std::path::PathBuf {
    goat2_engine_api::vault_fence::program::unchangeable("systemctl").unwrap_or_else(|error| {
        goat2_host_kit::fenced_start::log_refusal("systemctl", &error);
        "/nonexistent/changed-by-agents".into()
    })
}

/// Polls a transient user unit until it is no longer active (a collected unit reads `inactive`):
/// true, or false once `until_ms` passed first. A failed or hung read is never an end, and neither is
/// a unit systemd does not know (`LoadState=not-found`) unless it was confirmed started or `seen`
/// loaded before: an unconfirmed start whose unit never appeared may still come up (#4768).
fn wait_for_unit_end(
    unit: &str,
    bus_env: &super::systemd::ManagerEnv,
    until_ms: u64,
    seen: &mut bool,
) -> bool {
    use std::process::{Command, Stdio};
    super::updater_fence::poll_until(until_ms, Duration::from_secs(5), unix_ms_now, || {
        let mut cmd = Command::new(systemctl());
        {
            use goat2_engine_api::spawn_guard::NoConsoleWindow;
            cmd.no_console_window();
        }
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
            super::systemd::property_value(&text, key)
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
