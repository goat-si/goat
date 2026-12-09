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

use super::fleet_updater::FleetUpdater;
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
    /// [UPDATER_DEADLINE] as its deadline, and returns how to watch and end that updater.
    fn start_server_replacement(&self, version: &str) -> Result<UpdaterWatch, String>;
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

impl AutoUpdateRunner {
    /// `path` keeps the record across restarts (`<dataDir>/auto-update.json`); None keeps it in
    /// memory only.
    pub fn new(
        updater: Arc<FleetUpdater>,
        host: Arc<dyn AutoUpdateHost>,
        path: Option<PathBuf>,
    ) -> Self {
        let record = path
            .as_deref()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice::<Record>(&bytes).ok())
            .unwrap_or_default();
        Self {
            updater,
            host,
            path,
            record: Mutex::new(record),
        }
    }

    /// Whether this Child's server stops waiting for its Home (#4768): the Home does not update its
    /// own server, or the wait for this release began [policy::MAX_HOME_SERVER_WAIT_MS] ago.
    fn home_server_wait_over(&self, local: &[Candidate], home: Option<Switches>, now: u64) -> bool {
        if home.is_some_and(|switches| !switches.servers) {
            return true;
        }
        let Some(to) = local
            .iter()
            .find(|c| c.kind == ItemKind::Server)
            .map(|c| c.to_version.clone())
        else {
            return false;
        };
        let mut record = self.lock();
        let since = match &record.home_server_wait {
            Some(wait) if wait.to == to => wait.since_ms,
            _ => {
                record.home_server_wait = Some(HomeServerWait { to, since_ms: now });
                now
            }
        };
        now.saturating_sub(since) >= policy::MAX_HOME_SERVER_WAIT_MS
    }

    /// The last round's state, as peers and the Update dialog show it.
    pub fn state(&self) -> Option<FleetAutoUpdateState> {
        self.lock().last.clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Record> {
        self.record.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn save(&self, record: &Record) {
        let Some(path) = self.path.as_deref() else {
            return;
        };
        let Ok(bytes) = serde_json::to_vec_pretty(record) else {
            return;
        };
        // Flushed before it replaces the record: a crash leaves the old or the new one (#4768).
        if let Err(e) = crate::update::activation::write_atomic(path, &bytes) {
            tracing::warn!(error = %e, "auto-update: could not save the record");
        }
    }

    fn finish(&self, last: FleetAutoUpdateState) -> FleetAutoUpdateState {
        let mut record = self.lock();
        record.last = Some(last.clone());
        let snapshot = record.clone();
        drop(record);
        self.save(&snapshot);
        last
    }

    /// Wakes every [policy::ACTIVATION_INTERVAL_MS] until `stop` turns true. The first round runs
    /// one interval after start, as GOAT 1 waits before its first activation (autoUpdate.ts:120).
    pub async fn run(self: Arc<Self>, mut stop: tokio::sync::watch::Receiver<bool>) {
        // Child server updates a restart of this Hub deferred (#4768), resumed once Pen links are up;
        // it ends with this loop, also when the host aborts it.
        let _rollout = super::fleet_updater::AbortOnDrop(tokio::spawn(
            Arc::clone(&self.updater).run_rollout(Duration::from_secs(60)),
        ));
        loop {
            let wait = tokio::time::sleep(Duration::from_millis(policy::ACTIVATION_INTERVAL_MS));
            tokio::select! {
                () = wait => {}
                changed = stop.changed() => {
                    if changed.is_err() || *stop.borrow() {
                        return;
                    }
                    continue;
                }
            }
            if *stop.borrow() {
                return;
            }
            let state = self.run_round().await;
            tracing::info!(outcome = ?state.outcome, detail = ?state.detail, "auto-update round");
        }
    }

    /// One round: read this machine's rows (and its Home's when it is an OpenCodex Child), decide
    /// with [policy::plan_round], update what is due, record the outcome.
    pub async fn run_round(&self) -> FleetAutoUpdateState {
        let now = self.host.now_ms();
        let own = self.host.switches();
        if let Some(quiet) = self.quiet_until_next_check(own, now).await {
            return quiet;
        }
        let mut check = match self.local_check().await {
            Ok(check) => check,
            Err(why) => {
                let next = now + policy::ACTIVATION_INTERVAL_MS;
                return self.finish(state(
                    own,
                    None,
                    FleetAutoUpdateOutcome::Waiting,
                    Some(why),
                    now,
                    Some(next),
                ));
            }
        };
        // A part of this machine's check that failed (the runtime probe on Windows) stays visible:
        // a round that has nothing else to do says so instead of "up to date".
        let partial_failure = check
            .errors
            .iter()
            .find(|e| e.host == "local")
            .map(|e| format!("Could not check part of this machine: {}", e.error));
        {
            let mut record = self.lock();
            record.last_check_ms = now;
            record.server_feed = local_server_feed(&check);
        }
        let role = local_role(&check);
        let mut follows_home = None;
        let mut home_view = None;
        let mut home_switches = None;
        let mut home_label = None;
        let mut children_busy: Option<u32> = Some(0);
        // Probing the whole fleet costs an SSH round trip per machine: a Child does it when an
        // OpenCodex update (the only one that follows its Home) is due, or hourly to find its Home
        // again; a Home does it before it restarts OpenCodex, to see that every Child is idle.
        let local = self.local_candidates(&check);
        if role == Some(Role::Child) {
            // OpenCodex and the server (#4768: it waits, bounded, for a Home that is behind) read
            // their Home's rows now.
            let gated = local
                .iter()
                .any(|c| matches!(c.kind, ItemKind::OpenCodex | ItemKind::Server));
            let cached = self
                .lock()
                .home
                .clone()
                .filter(|h| now.saturating_sub(h.found_ms) < policy::CHECK_INTERVAL_MS);
            let home = match cached {
                Some(home) if !gated => Some((home.target_id, home.label, None)),
                _ => {
                    check = self.updater.check_with_force(true, None, true).await;
                    let found = find_home(&check);
                    self.lock().home = found.as_ref().map(|(target_id, label, _)| HomeRef {
                        target_id: target_id.clone(),
                        label: label.clone(),
                        found_ms: now,
                    });
                    found.map(|(id, label, view)| (id, label, Some(view)))
                }
            };
            if let Some((target_id, label, view)) = home {
                home_switches = self.host.home_switches(&target_id).await;
                follows_home = home_switches.map(|_| label.clone());
                home_label = Some(label);
                home_view = view;
                if let Some(view) = home_view.as_mut() {
                    view.server_wait_over = self.home_server_wait_over(&local, home_switches, now);
                }
            }
        } else if role == Some(Role::Home) && local.iter().any(|c| c.kind == ItemKind::OpenCodex) {
            check = self.updater.check_with_force(true, None, true).await;
            let children: Vec<String> = check
                .runtimes
                .iter()
                .filter(|e| {
                    e.host != "local"
                        && e.kind == FleetRuntimeKind::Opencodex
                        && e.open_codex_role == Some(OpenCodexRole::Child)
                })
                .map(|e| target_id_of(&e.id, &e.runtime).to_owned())
                .collect();
            children_busy = Some(0);
            for child in &children {
                children_busy = match (children_busy, self.host.machine_busy(child).await) {
                    (Some(sum), Some(n)) => Some(sum.saturating_add(n)),
                    _ => None,
                };
            }
            // A Child the check did not reach (timed out, still running, or failed) has no row
            // here and may be working: an incomplete fleet is never read as idle.
            if check.checking_more || !check.timed_out_hosts.is_empty() || !check.errors.is_empty()
            {
                children_busy = None;
            }
        }
        // The whole-fleet check re-probed this machine and replaced the rows apply reads: when it
        // reports another OpenCodex role, nothing is planned on the role read first (an OpenCodex
        // apply would run without the Home or Children checks that role required).
        if local_role(&check) != role {
            return self.finish(state(
                own,
                None,
                FleetAutoUpdateOutcome::Waiting,
                Some(
                    "This machine's OpenCodex role changed during the check; checking again soon"
                        .to_owned(),
                ),
                now,
                Some(now + policy::ACTIVATION_INTERVAL_MS),
            ));
        }
        let switches = policy::effective_switches(own, role, home_switches);
        // A Child that cannot read its Home's switches updates no runtime; its server still follows
        // this machine's own switch (GOAT 1 never ties the server to OpenCodex).
        let home_unread = (role == Some(Role::Child) && home_switches.is_none()).then(|| {
            let home = home_label.unwrap_or_else(|| "its OpenCodex Home".to_owned());
            format!("Waiting to read {home}'s automatic-update settings")
        });

        if let Some(done) = self.settle_pending_server(&check, switches, &follows_home, now) {
            return done;
        }

        let candidates = self.local_candidates(&check);
        let memory = {
            let record = self.lock();
            Memory {
                failures: record.failures.clone(),
                not_before_ms: record.not_before_ms,
            }
        };
        let context = policy::Context {
            busy_threads: self.host.busy_threads(),
            role,
            home: home_view.as_ref(),
            children_busy,
        };
        let plan = policy::plan_round(switches, &context, &candidates, &memory, now);
        if let Some(wait) = plan.wait {
            let (outcome, detail, next) = match wait {
                Wait::Off => (FleetAutoUpdateOutcome::Off, None, None),
                Wait::Busy { threads } => (
                    FleetAutoUpdateOutcome::Waiting,
                    Some(format!(
                        "Waiting for {threads} running thread{} to finish",
                        if threads == 1 { "" } else { "s" }
                    )),
                    Some(now + policy::ACTIVATION_INTERVAL_MS),
                ),
                Wait::ActivityUnknown => (
                    FleetAutoUpdateOutcome::Waiting,
                    Some("Waiting: could not read this machine's activity".to_owned()),
                    Some(now + policy::ACTIVATION_INTERVAL_MS),
                ),
                Wait::BackingOff { until_ms } => (
                    FleetAutoUpdateOutcome::Waiting,
                    self.lock()
                        .last_failure
                        .clone()
                        .map(|d| format!("Retrying after a failure: {d}")),
                    Some(until_ms),
                ),
            };
            return self.finish(state(switches, follows_home, outcome, detail, now, next));
        }
        if plan.apply.is_empty() {
            // Say why runtimes wait only when one is held back for it: an unread Home turns this
            // Child's runtime switch off (effective_switches). Other reasons (gave up) show as such.
            let held_for_home = plan
                .held
                .iter()
                .any(|(c, h)| c.kind != ItemKind::Server && *h == Held::SwitchedOff);
            if let Some(detail) = home_unread.filter(|_| held_for_home) {
                return self.finish(state(
                    switches,
                    None,
                    FleetAutoUpdateOutcome::Waiting,
                    Some(detail),
                    now,
                    Some(now + policy::ACTIVATION_INTERVAL_MS),
                ));
            }
            let held = held_state(switches, follows_home.clone(), &plan.held, now);
            if let Some(detail) =
                partial_failure.filter(|_| held.outcome == FleetAutoUpdateOutcome::UpToDate)
            {
                return self.finish(state(
                    switches,
                    follows_home,
                    FleetAutoUpdateOutcome::Waiting,
                    Some(detail),
                    now,
                    Some(now + policy::ACTIVATION_INTERVAL_MS),
                ));
            }
            return self.finish(held);
        }

        let (servers, runtimes): (Vec<Candidate>, Vec<Candidate>) = plan
            .apply
            .into_iter()
            .partition(|c| c.kind == ItemKind::Server);
        let mut outcomes: Vec<(Candidate, bool)> = Vec::new();
        let mut done: Vec<String> = Vec::new();
        let mut failed: Vec<String> = Vec::new();

        // Close admission, then look again: a run that started after the plan keeps everything
        // for the next round. The hold lasts through every replacement of this round.
        let Some(hold) = self.host.hold_new_work() else {
            let threads = self.host.busy_threads().unwrap_or(1);
            return self.finish(state(
                switches,
                follows_home,
                FleetAutoUpdateOutcome::Waiting,
                Some(format!(
                    "Waiting for {threads} running thread{} to finish",
                    if threads == 1 { "" } else { "s" }
                )),
                now,
                Some(now + policy::ACTIVATION_INTERVAL_MS),
            ));
        };
        // Released only once this machine's own updates have ended, also when an installer outlives its wait
        // or this round is cancelled (fleet_updater::SettlingHolds).
        let hold = self.updater.settling_hold(hold);

        if !runtimes.is_empty() {
            let ids: Vec<String> = runtimes.iter().map(|c| c.id.clone()).collect();
            // Exactly the versions this round validated (a Child's against its Home).
            let expected: std::collections::HashMap<String, String> = runtimes
                .iter()
                .map(|c| (c.id.clone(), c.to_version.clone()))
                .collect();
            let apply = self.updater.apply_expecting(Vec::new(), ids, &expected);
            match tokio::time::timeout(ROUND_APPLY_DEADLINE, apply).await {
                Ok(result) => {
                    for candidate in runtimes {
                        let item = result.runtimes.iter().find(|r| r.id == candidate.id);
                        match item.map(|r| (r.status, r.error.clone(), r.to_version.clone())) {
                            Some((FleetApplyItemStatus::Updated, _, Some(now_on)))
                                if candidate.from_version.as_deref() == Some(now_on.as_str()) =>
                            {
                                // The updater ran but the runtime still reports its old version.
                                failed.push(format!("{}: still on {now_on}", candidate.label));
                                outcomes.push((candidate, false));
                            }
                            Some((
                                FleetApplyItemStatus::Updated
                                | FleetApplyItemStatus::AlreadyCurrent,
                                _,
                                _,
                            )) => {
                                done.push(delta(&candidate));
                                outcomes.push((candidate, true));
                            }
                            Some((FleetApplyItemStatus::Skipped, error, _)) => {
                                failed.push(format!(
                                    "{}: {}",
                                    candidate.label,
                                    error.unwrap_or_else(|| "skipped".to_owned())
                                ))
                            }
                            Some((FleetApplyItemStatus::Failed, error, _)) => {
                                failed.push(format!(
                                    "{}: {}",
                                    candidate.label,
                                    error.unwrap_or_else(|| "failed".to_owned())
                                ));
                                outcomes.push((candidate, false));
                            }
                            None => {
                                failed.push(format!("{}: no result", candidate.label));
                                outcomes.push((candidate, false));
                            }
                        }
                    }
                }
                Err(_) => {
                    for candidate in runtimes {
                        failed.push(format!(
                            "{}: did not finish in {} min",
                            candidate.label,
                            ROUND_APPLY_DEADLINE.as_secs() / 60
                        ));
                        outcomes.push((candidate, false));
                    }
                }
            }
        }

        // The server goes last: its replacement restarts this host. Admission stays closed until
        // the restart, or until the updater has ended ([hold_until_updater_ends]). A runtime
        // that failed this round never holds it back (GOAT 1 updates its server on its own loop,
        // autoUpdate.ts:104-216); that failure stays in the record and the state's detail.
        if let Some(server) = servers.into_iter().next() {
            let pending = PendingServer {
                id: server.id.clone(),
                from: server.from_version.clone(),
                to: server.to_version.clone(),
                started_ms: now,
            };
            self.record(&outcomes, now);
            {
                let mut record = self.lock();
                record.pending_server = Some(pending);
                let mut summary = done.clone();
                summary.push(delta(&server));
                let mut summary = summary.join(", ");
                if !failed.is_empty() {
                    let failure = failed.join("; ");
                    record.last_failure = Some(failure.clone());
                    summary = format!("{summary}; {failure}");
                }
                record.last = Some(state(
                    switches,
                    follows_home.clone(),
                    FleetAutoUpdateOutcome::Updating,
                    Some(summary),
                    now,
                    None,
                ));
                let snapshot = record.clone();
                drop(record);
                self.save(&snapshot);
            }
            outcomes.clear();
            // The start blocks (systemd-run's confirmation; on Windows schtasks and PowerShell
            // through task::ProcessRunner, which drives a runtime of its own and panics on an async
            // worker): it runs on the blocking pool.
            let started = {
                let host = Arc::clone(&self.host);
                let version = server.to_version.clone();
                tokio::task::spawn_blocking(move || host.start_server_replacement(&version))
                    .await
                    .unwrap_or_else(|e| Err(format!("could not start the server update: {e}")))
            };
            match started {
                Err(error) => {
                    let mut record = self.lock();
                    record.pending_server = None;
                    drop(record);
                    failed.push(format!("{SERVER_LABEL}: {error}"));
                    outcomes.push((server, false));
                }
                Ok(watch) => {
                    tokio::spawn(hold_until_updater_ends(watch, Arc::clone(&self.host), hold));
                    return self.state().unwrap_or_else(|| {
                        state(
                            switches,
                            follows_home,
                            FleetAutoUpdateOutcome::Updating,
                            None,
                            now,
                            None,
                        )
                    });
                }
            }
        }

        drop(hold);
        let next = self.record(&outcomes, now);
        let (outcome, detail) = if failed.is_empty() {
            (FleetAutoUpdateOutcome::Updated, done.join(", "))
        } else if done.is_empty() {
            (FleetAutoUpdateOutcome::Failed, failed.join("; "))
        } else {
            (
                FleetAutoUpdateOutcome::Failed,
                format!("{}; {}", done.join(", "), failed.join("; ")),
            )
        };
        if outcome == FleetAutoUpdateOutcome::Failed {
            self.lock().last_failure = Some(detail.clone());
        }
        self.finish(state(
            switches,
            follows_home,
            outcome,
            Some(detail),
            now,
            next,
        ))
    }

    /// GOAT 1 reads the release feed every 6 h (autoUpdate.ts:29): when the last round found
    /// nothing to do (or its switches were off) and they have not changed, the next runtime probe
    /// waits for [policy::CHECK_INTERVAL_MS]. Busy, failed and updating rounds keep the 10 min pace.
    /// A host that replaces its own server still reads the server feed alone every round (one small
    /// cached HTTP read): a new release ends the quiet at once, so an idle machine takes it within
    /// [policy::ACTIVATION_INTERVAL_MS] (owner 2026-12-05: idle machines update first).
    async fn quiet_until_next_check(
        &self,
        own: Switches,
        now: u64,
    ) -> Option<FleetAutoUpdateState> {
        let (last, seen) = {
            let record = self.lock();
            let last = record.last.clone()?;
            let quiet = matches!(
                last.outcome,
                FleetAutoUpdateOutcome::UpToDate | FleetAutoUpdateOutcome::Off
            ) && record.pending_server.is_none()
                && last.follows_home.is_none()
                && last.runtimes == own.runtimes
                && last.servers == own.servers
                && now.saturating_sub(record.last_check_ms) < policy::CHECK_INTERVAL_MS;
            if !quiet {
                return None;
            }
            (last, record.server_feed.clone())
        };
        if own.servers && self.host.replaces_own_server() {
            let feed = self.updater.latest_server_release().await;
            if feed.is_some_and(|feed| seen.as_deref().map(str::trim) != Some(feed.trim())) {
                return None;
            }
        }
        Some(last)
    }

    /// This machine's rows, fresh (forced past the 60 s probe cache) and complete: a check that is
    /// still running after the 15 s soft budget is joined until [LOCAL_CHECK_PATIENCE]; a check
    /// that cannot finish, or that read nothing for this machine, is never read as "up to date".
    /// When only part of it failed (the runtime probe on Windows, or a server probe), the rows it
    /// did read still update on their own: a missing row is never a candidate, so nothing moves
    /// on a guess (a missing OpenCodex row leaves the role unknown).
    async fn local_check(&self) -> Result<FleetUpdateCheckResult, String> {
        let hosts = Some(vec!["local".to_owned()]);
        let mut check = self
            .updater
            .check_with_force(true, hosts.clone(), true)
            .await;
        let deadline = tokio::time::Instant::now() + LOCAL_CHECK_PATIENCE;
        while check.checking_more && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_secs(5)).await;
            check = self
                .updater
                .check_with_force(true, hosts.clone(), false)
                .await;
        }
        if check.checking_more || check.timed_out_hosts.iter().any(|h| h == "local") {
            return Err("Could not finish checking this machine; trying again soon".to_owned());
        }
        let read_local_rows = check.app_and_servers.iter().any(|e| e.host == "local")
            || check.runtimes.iter().any(|e| e.host == "local");
        if let Some(error) = check
            .errors
            .iter()
            .find(|e| e.host == "fleet" || (e.host == "local" && !read_local_rows))
        {
            return Err(format!("Could not check this machine: {}", error.error));
        }
        for error in check.errors.iter().filter(|e| e.host == "local") {
            tracing::warn!(error = %error.error, "auto-update: part of this machine's check failed");
        }
        Ok(check)
    }

    /// Applies [policy::record_round] to the stored record; returns when the next attempt may run.
    fn record(&self, outcomes: &[(Candidate, bool)], now: u64) -> Option<u64> {
        let mut record = self.lock();
        let mut memory = Memory {
            failures: std::mem::take(&mut record.failures),
            not_before_ms: record.not_before_ms,
        };
        policy::record_round(&mut memory, outcomes, now);
        record.failures = memory.failures;
        record.not_before_ms = memory.not_before_ms;
        (record.not_before_ms > now).then_some(record.not_before_ms)
    }

    /// Confirms or fails a server replacement started in an earlier round; while it is still
    /// within [SERVER_CONFIRM_MS] nothing else starts.
    fn settle_pending_server(
        &self,
        check: &FleetUpdateCheckResult,
        switches: Switches,
        follows_home: &Option<String>,
        now: u64,
    ) -> Option<FleetAutoUpdateState> {
        let pending = self.lock().pending_server.clone()?;
        let current = check
            .app_and_servers
            .iter()
            .find(|e| e.host == "local" && e.kind == FleetServerKind::HostServer)
            .and_then(|e| e.current_version.clone());
        let candidate = Candidate {
            id: pending.id.clone(),
            kind: ItemKind::Server,
            label: SERVER_LABEL.to_owned(),
            from_version: pending.from.clone(),
            to_version: pending.to.clone(),
        };
        // This round could not read the server's version (its probe failed): neither confirmed
        // nor failed. The replacement stays pending and is judged on a round that reads it.
        let Some(current) = current else {
            return Some(self.finish(state(
                switches,
                follows_home.clone(),
                FleetAutoUpdateOutcome::Waiting,
                Some(format!(
                    "{}: could not read this machine's server version to confirm it; checking again soon",
                    delta(&candidate)
                )),
                now,
                Some(now + policy::ACTIVATION_INTERVAL_MS),
            )));
        };
        // On the target or past it (a later release, or the same one spelled `v0.5.0`): confirmed
        // (#4768: an exact string never confirmed a server that came back newer).
        let came_back =
            current.trim() == pending.to.trim() || policy::version_at_least(&current, &pending.to);
        if !came_back && now.saturating_sub(pending.started_ms) < SERVER_CONFIRM_MS {
            return Some(state(
                switches,
                follows_home.clone(),
                FleetAutoUpdateOutcome::Updating,
                Some(delta(&candidate)),
                now,
                Some(pending.started_ms + SERVER_CONFIRM_MS),
            ));
        }
        self.lock().pending_server = None;
        let next = self.record(&[(candidate.clone(), came_back)], now);
        let last = if came_back {
            state(
                switches,
                follows_home.clone(),
                FleetAutoUpdateOutcome::Updated,
                Some(delta(&candidate)),
                now,
                None,
            )
        } else {
            let detail = format!(
                "{}: did not come back on {} (still {})",
                SERVER_LABEL, pending.to, current
            );
            self.lock().last_failure = Some(detail.clone());
            state(
                switches,
                follows_home.clone(),
                FleetAutoUpdateOutcome::Failed,
                Some(detail),
                now,
                next,
            )
        };
        Some(self.finish(last))
    }

    fn local_candidates(&self, check: &FleetUpdateCheckResult) -> Vec<Candidate> {
        let mut out: Vec<Candidate> = check
            .runtimes
            .iter()
            .filter(|e| e.host == "local" && e.selectable && e.update_available)
            .filter_map(|e| {
                Some(Candidate {
                    id: e.id.clone(),
                    kind: if e.kind == FleetRuntimeKind::Opencodex {
                        ItemKind::OpenCodex
                    } else {
                        ItemKind::ProviderCli
                    },
                    label: runtime_label(&e.runtime),
                    from_version: e.current_version.clone(),
                    to_version: e.available_version.clone()?,
                })
            })
            .collect();
        if self.host.replaces_own_server() {
            out.extend(
                check
                    .app_and_servers
                    .iter()
                    .filter(|e| {
                        e.host == "local"
                            && e.kind == FleetServerKind::HostServer
                            && e.selectable
                            && e.update_available
                    })
                    .filter_map(|e| {
                        Some(Candidate {
                            id: e.id.clone(),
                            kind: ItemKind::Server,
                            label: SERVER_LABEL.to_owned(),
                            from_version: e.current_version.clone(),
                            to_version: e.available_version.clone()?,
                        })
                    }),
            );
        }
        out
    }
}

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

fn held_state(
    switches: Switches,
    follows_home: Option<String>,
    held: &[(Candidate, Held)],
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
            Held::GaveUp { attempts } => Some(format!(
                "{} failed {attempts} times; update it from the Update dialog",
                delta(c)
            )),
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
    argv
}

/// Where the detached updater runs (see [updater_placement]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UpdaterPlacement {
    /// Its own transient systemd user unit (`systemd-run --user`).
    TransientUnit,
    /// Its own one-shot Windows scheduled task, in a Job Object of its own
    /// ([super::windows_detached::start_transient_task]).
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
/// ([super::windows_detached::spawn_detached]).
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
fn placement_here(bus_env: Option<&super::systemd::ManagerEnv>) -> UpdaterPlacement {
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
fn unit_main_pid(unit: &str, user_env: Option<&super::systemd::ManagerEnv>) -> Option<u32> {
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
    super::systemd::property_value(&String::from_utf8_lossy(&out.stdout), "MainPID")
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
fn user_bus_env() -> Option<super::systemd::ManagerEnv> {
    let env = super::systemd::user_manager_env();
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

/// Applies [super::systemd::ManagerEnv] to a command: sets or removes each variable.
fn with_manager_env(cmd: &mut std::process::Command, env: &super::systemd::ManagerEnv) {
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
/// a fence (`--fence-file`, [super::updater_fence]); the receiver resolves once it can no longer stop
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

/// Whether a server updater this host started may still be running ([super::updater_fence::running]).
/// While it does no other server updater starts and the fleet updater starts no other update here.
#[must_use]
pub fn server_updater_running() -> bool {
    super::updater_fence::running(unix_ms_now())
}

/// Whether a server updater this host started may still stop or restart this server: admission
/// stays closed while it does ([super::updater_fence::may_stop]).
#[must_use]
pub fn server_stop_possible() -> bool {
    super::updater_fence::may_stop(unix_ms_now())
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
            super::updater_fence::release(self.generation);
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
        .saturating_add(super::updater_fence::grace_ms());
    super::updater_fence::claim(now, until).map(|generation| UpdaterClaim {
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
    super::updater_fence::sweep_fences(data_dir, std::time::SystemTime::now());
    let fence = super::updater_fence::fence_path(data_dir, claim.generation);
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
    let plan = |confirmed| super::updater_fence::WatchPlan {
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
        cmd.args(super::updater_fence::systemd_run_args(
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
    let spawned = super::windows_detached::spawn_detached(&mut cmd);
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
        super::updater_fence::watch(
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
    plan: impl FnOnce(bool) -> super::updater_fence::WatchPlan,
    mut claim: UpdaterClaim,
) -> Result<UpdaterWatch, String> {
    use super::windows_detached as detached;
    const PREFIX: &str = "goat2-auto-update";
    let name = detached::transient_task_name(PREFIX, std::process::id(), unix_ms_now().into());
    let task =
        detached::start_transient_task(&super::task::ProcessRunner, argv, log, PREFIX, &name)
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
        let runner = super::task::ProcessRunner;
        let not_after_ms = plan.not_after_ms;
        super::updater_fence::watch(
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

/// Polls a one-shot task until it is over ([super::windows_detached::task_is_over]): true, or false
/// once `until_ms` passed first. A read that fails is retried, never read as an end.
pub(crate) fn task_over_by(
    runner: &dyn super::task::Runner,
    name: &str,
    confirmed: bool,
    not_after_ms: u64,
    until_ms: u64,
    now_ms: impl Fn() -> u64 + Copy,
    step: Duration,
) -> bool {
    use super::windows_detached as detached;
    super::updater_fence::poll_until(until_ms, step, now_ms, || {
        detached::task_end(runner, name)
            .is_ok_and(|end| detached::task_is_over(end, confirmed, now_ms(), not_after_ms))
    })
}

/// Waits up to `timeout` for the `systemd-run` client. `true`: it exited 0, the manager created
/// the unit. `false`: anything else (a nonzero exit cannot tell a refusal from a start whose reply
/// was lost; no answer is killed); `stop` then asks the manager to stop the unit in case it came
/// up, and the caller treats the unit as possibly started.
fn confirm_unit_started(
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
    super::updater_fence::poll_until(until_ms, Duration::from_millis(500), unix_ms_now, || {
        let mut slot = child.lock().unwrap_or_else(|e| e.into_inner());
        let Some(running) = slot.as_mut() else {
            return true;
        };
        if let Ok(Some(_)) = running.try_wait() {
            *slot = None;
            return true;
        }
        false
    })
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
    bus_env: &super::systemd::ManagerEnv,
    until_ms: u64,
    seen: &mut bool,
) -> bool {
    use std::process::{Command, Stdio};
    super::updater_fence::poll_until(until_ms, Duration::from_secs(5), unix_ms_now, || {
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
    let out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .map_err(|e| format!("cannot open {}: {e}", log.display()))?;
    let err = out.try_clone().map_err(|e| e.to_string())?;
    let bus_env = user_bus_env();
    let placement = placement_here(bus_env.as_ref());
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
    let mut cmd = Command::new(if in_unit {
        "systemd-run"
    } else {
        program.as_str()
    });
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
