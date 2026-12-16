//! Applies for Pen members that apply their own updates over Pen (`fleet_update_apply`,
//! [crate::service::fleet_member]): each such machine gets its selected rows in one request, keyed as
//! it reports them (`local:server`, `local:<runtime>`), and its answer is keyed back to this fleet.
//!
//! One request per machine keeps its own order (servers, then runtimes, then its own server restart
//! last, after it answered). Across machines the fleet's order holds: a request goes out in the phase
//! its rows belong to. A machine with a Hub server (or no server row) and no OpenCodex Child row goes
//! with the Hub servers; one with a child server row after them (its server checked against the Hubs
//! as any child server); one with an OpenCodex Child row after every OpenCodex Home (that row skipped
//! when a Home failed).

use super::*;
use crate::service::fleet_member::{MemberApply, MemberReader};

/// Whose apply this is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ApplyMode {
    /// This machine's own: the Update dialog or automatic updates. It orders the fleet.
    Fleet,
    /// Another machine asked this one, a Pen member, for its own rows ([FleetUpdater::member_apply]):
    /// only this machine's rows, and the asker already ordered the fleet.
    Member,
}

impl ApplyMode {
    /// Whether an apply of this kind may update `target`.
    pub(super) fn reaches(self, target: &FleetTarget) -> bool {
        self == Self::Fleet || target.is_local
    }
}

/// One Pen member's selected rows.
pub(super) struct MemberBatch {
    pub(super) target: FleetTarget,
    pub(super) via_hub: bool,
    /// (request index, row).
    pub(super) servers: Vec<(usize, FleetServerUpdateEntry)>,
    pub(super) runtimes: Vec<FleetRuntimeUpdateEntry>,
    /// Results already settled here (skipped by the fleet's order).
    pub(super) settled: BatchResults,
    /// A person's "Force update now" (#4750): the member runs these rows even while threads work there.
    force: bool,
}

/// What a set of member requests settled.
#[derive(Default)]
pub(super) struct BatchResults {
    pub(super) servers: Vec<(usize, FleetApplyItemResult)>,
    /// With each row's OpenCodex role as this machine read it.
    pub(super) runtimes: Vec<(Option<OpenCodexRole>, FleetApplyItemResult)>,
}

impl BatchResults {
    fn extend(&mut self, other: BatchResults) {
        self.servers.extend(other.servers);
        self.runtimes.extend(other.runtimes);
    }
}

/// The selected rows of every member that applies its own updates, by target id, and whether the
/// apply is forced (#4750).
#[derive(Default)]
pub(super) struct MemberBatches(BTreeMap<String, MemberBatch>, bool);

/// [MemberBatches] by the phase they go out in.
#[derive(Default)]
pub(super) struct Phased {
    /// With the Hub servers.
    pub(super) hubs: Vec<MemberBatch>,
    /// With the child servers.
    pub(super) child_servers: Vec<MemberBatch>,
    /// With the OpenCodex Children.
    pub(super) children: Vec<MemberBatch>,
}

impl MemberBatches {
    pub(super) fn forced(force: bool) -> Self {
        Self(BTreeMap::new(), force)
    }

    fn batch(&mut self, target: &FleetTarget) -> &mut MemberBatch {
        let force = self.1;
        self.0
            .entry(target.id.clone())
            .or_insert_with(|| MemberBatch {
                target: target.clone(),
                via_hub: false,
                servers: Vec::new(),
                runtimes: Vec::new(),
                settled: BatchResults::default(),
                force,
            })
    }

    pub(super) fn add_server(
        &mut self,
        target: &FleetTarget,
        idx: usize,
        entry: FleetServerUpdateEntry,
    ) {
        self.batch(target).servers.push((idx, entry));
    }

    pub(super) fn add_runtime(&mut self, target: &FleetTarget, entry: FleetRuntimeUpdateEntry) {
        self.batch(target).runtimes.push(entry);
    }

    pub(super) fn into_batches(self) -> impl Iterator<Item = MemberBatch> {
        self.0.into_values()
    }
    /// Splits the batches by phase; `hub_hosts` as [FleetUpdater::apply] reads them.
    pub(super) fn phase(self, hub_hosts: &HashSet<String>) -> Phased {
        let mut phased = Phased::default();
        for batch in self.0.into_values() {
            if batch.has_child() {
                phased.children.push(batch);
            } else if batch
                .servers
                .iter()
                .all(|(_, entry)| hub_hosts.contains(&entry.host))
            {
                phased.hubs.push(batch);
            } else {
                phased.child_servers.push(batch);
            }
        }
        phased
    }
}

impl MemberBatch {
    pub(super) fn has_child(&self) -> bool {
        self.runtimes.iter().any(|entry| {
            entry.kind == FleetRuntimeKind::Opencodex
                && entry.open_codex_role == Some(OpenCodexRole::Child)
        })
    }

    /// Skips each server row `block` names a reason for (the child-server order).
    /// The ids of this batch's server rows `block` would skip ([MemberBatch::gate_servers]).
    pub(super) fn server_ids_blocked_by(
        &self,
        block: impl Fn(&FleetServerUpdateEntry) -> Option<String>,
    ) -> Vec<String> {
        self.servers
            .iter()
            .filter(|(_, entry)| block(entry).is_some())
            .map(|(_, entry)| entry.id.clone())
            .collect()
    }

    pub(super) fn gate_servers(
        &mut self,
        block: impl Fn(&FleetServerUpdateEntry) -> Option<String>,
    ) {
        let (blocked, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.servers)
            .into_iter()
            .map(|(idx, entry)| (block(&entry), idx, entry))
            .partition(|(reason, _, _)| reason.is_some());
        self.servers = kept
            .into_iter()
            .map(|(_, idx, entry)| (idx, entry))
            .collect();
        for (reason, idx, entry) in blocked {
            let reason = reason.unwrap_or_default();
            self.settled.servers.push((
                idx,
                FleetApplyItemResult {
                    id: entry.id,
                    host: entry.host,
                    target: server_kind_target_name(entry.kind).to_string(),
                    status: FleetApplyItemStatus::Skipped,
                    from_version: entry.current_version,
                    to_version: None,
                    open_codex_role: None,
                    error: Some(format!("skipped child server update: {reason}")),
                    waiting: None,
                },
            ));
        }
    }

    /// Skips the OpenCodex Child row because `home_failure`.
    pub(super) fn skip_children(&mut self, home_failure: &str) {
        let (children, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.runtimes)
            .into_iter()
            .partition(|entry| {
                entry.kind == FleetRuntimeKind::Opencodex
                    && entry.open_codex_role == Some(OpenCodexRole::Child)
            });
        self.runtimes = kept;
        for entry in children {
            self.settled.runtimes.push((
                Some(OpenCodexRole::Child),
                FleetApplyItemResult {
                    id: entry.id,
                    host: entry.host,
                    target: entry.runtime,
                    status: FleetApplyItemStatus::Skipped,
                    from_version: entry.current_version,
                    to_version: None,
                    open_codex_role: Some(OpenCodexRole::Child),
                    error: Some(format!(
                        "skipped OpenCodex Child update because {home_failure}"
                    )),
                    waiting: None,
                },
            ));
        }
    }
}

/// Sends each batch to its machine (all at once: each is one request there) and keys the answers
/// back to this fleet.
pub(super) async fn run_member_batches(
    reader: Option<Arc<dyn MemberReader>>,
    batches: Vec<MemberBatch>,
    wait: Duration,
) -> BatchResults {
    let mut results = BatchResults::default();
    let mut set: JoinSet<BatchResults> = JoinSet::new();
    let mut sent = Vec::new();
    for batch in batches {
        let reader = reader.clone();
        sent.push((batch.servers.clone(), batch.runtimes.clone()));
        set.spawn(async move { run_member_batch(reader.as_deref(), batch, wait).await });
    }
    let mut done = 0usize;
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok(batch) => {
                done += 1;
                results.extend(batch);
            }
            Err(err) => tracing::warn!(error = %err, "fleet member apply task aborted"),
        }
    }
    if done < sent.len() {
        // A task that ended without a result may have sent its request: its rows say so.
        let answered: HashSet<String> = results
            .servers
            .iter()
            .map(|(_, r)| r.id.clone())
            .chain(results.runtimes.iter().map(|(_, r)| r.id.clone()))
            .collect();
        let lost = "the request to that machine was lost; it may still have run there, so check again before retrying";
        for (servers, runtimes) in sent {
            for (idx, entry) in servers {
                if !answered.contains(&entry.id) {
                    results
                        .servers
                        .push((idx, failed_server_result(&entry, lost.to_owned())));
                }
            }
            for entry in runtimes {
                if !answered.contains(&entry.id) {
                    results.runtimes.push((
                        entry.open_codex_role,
                        failed_runtime_result(&entry, lost.to_owned()),
                    ));
                }
            }
        }
    }
    results
}

// Only rows on the receiving machine itself have local wire ids.
fn wire_id(target: &FleetTarget, host: &str, id: &str, name: &str) -> String {
    if target.host == host {
        format!("local:{name}")
    } else {
        id.to_owned()
    }
}

pub(super) async fn run_member_batch(
    reader: Option<&dyn MemberReader>,
    batch: MemberBatch,
    wait: Duration,
) -> BatchResults {
    let MemberBatch {
        target,
        servers,
        runtimes,
        settled: mut results,
        via_hub,
        force,
    } = batch;
    let mut send_runtimes = Vec::new();
    for entry in runtimes {
        match check_runtime_entry_actionable(&entry) {
            Some(settled) => results.runtimes.push((entry.open_codex_role, settled)),
            None => send_runtimes.push(entry),
        }
    }
    if servers.is_empty() && send_runtimes.is_empty() {
        return results;
    }
    let server_ids = servers
        .iter()
        .map(|(_, entry)| {
            wire_id(
                &target,
                &entry.host,
                &entry.id,
                server_kind_target_name(entry.kind),
            )
        })
        .collect();
    let runtime_ids = send_runtimes
        .iter()
        .map(|entry| wire_id(&target, &entry.host, &entry.id, &entry.runtime))
        .collect();
    let answer = match reader {
        Some(reader) if via_hub => {
            reader
                .hub_apply(&target, server_ids, runtime_ids, wait, force)
                .await
        }
        Some(reader) => {
            reader
                .apply(&target, server_ids, runtime_ids, wait, force)
                .await
        }
        None => MemberApply::NotRun("this machine cannot ask other machines to update".into()),
    };
    if let MemberApply::Waiting(why) = &answer {
        let wait = FleetApplyWaiting {
            reason: FleetApplyWaitReasonKnown::ActivityUnknown.into(),
            busy_threads: None,
        };
        let note = format!(
            "{} {why}; threads there may be interrupted",
            target.machine_label
        );
        for (idx, entry) in servers {
            let mut item = waiting_server_result(&entry, &target, wait.clone());
            item.error = Some(note.clone());
            results.servers.push((idx, item));
        }
        for entry in send_runtimes {
            let mut item = waiting_runtime_result(&entry, &target, wait.clone());
            item.error = Some(note.clone());
            results.runtimes.push((entry.open_codex_role, item));
        }
        return results;
    }
    let failure = match &answer {
        MemberApply::Applied(_) => None,
        MemberApply::NotRun(why) => Some(format!("{} did not update: {why}", target.machine_label)),
        MemberApply::Unknown(why) => Some(format!(
            "{} did not answer the update ({why}); it may still have run there, so check again before retrying",
            target.machine_label
        )),
        MemberApply::Waiting(_) => None,
    };
    let applied = match answer {
        MemberApply::Applied(result) => Some(result),
        _ => None,
    };
    let missing = || {
        format!(
            "{} answered without a result for this update; check again",
            target.machine_label
        )
    };
    for (idx, entry) in servers {
        let own = wire_id(
            &target,
            &entry.host,
            &entry.id,
            server_kind_target_name(entry.kind),
        );
        let result = match (&failure, &applied) {
            (Some(why), _) => failed_server_result(&entry, why.clone()),
            (None, Some(applied)) => applied
                .servers
                .iter()
                .find(|item| item.id.eq_ignore_ascii_case(&own))
                .map(|item| keyed(item.clone(), &entry.id, &entry.host))
                .unwrap_or_else(|| failed_server_result(&entry, missing())),
            (None, None) => failed_server_result(&entry, missing()),
        };
        results.servers.push((idx, result));
    }
    for entry in send_runtimes {
        let own = wire_id(&target, &entry.host, &entry.id, &entry.runtime);
        let result = match (&failure, &applied) {
            (Some(why), _) => failed_runtime_result(&entry, why.clone()),
            (None, Some(applied)) => applied
                .runtimes
                .iter()
                .find(|item| item.id.eq_ignore_ascii_case(&own))
                .map(|item| keyed(item.clone(), &entry.id, &entry.host))
                .unwrap_or_else(|| failed_runtime_result(&entry, missing())),
            (None, None) => failed_runtime_result(&entry, missing()),
        };
        results.runtimes.push((entry.open_codex_role, result));
    }
    results
}

/// A member's result for its own row, keyed to this fleet's row.
fn keyed(mut item: FleetApplyItemResult, id: &str, host: &str) -> FleetApplyItemResult {
    id.clone_into(&mut item.id);
    host.clone_into(&mut item.host);
    item
}

/// Why OpenCodex Children must not update after this Home row's outcome; None when the Home is done.
pub(super) fn home_failure_of(outcome: &FleetApplyItemResult) -> Option<String> {
    if matches!(
        outcome.status,
        FleetApplyItemStatus::Updated | FleetApplyItemStatus::AlreadyCurrent
    ) {
        return None;
    }
    let why = outcome
        .error
        .clone()
        .filter(|e| !e.trim().is_empty())
        .unwrap_or_else(|| "it gave no reason".to_owned());
    Some(if outcome.status == FleetApplyItemStatus::Failed {
        format!("Home failed on `{}`: {why}", outcome.host)
    } else {
        format!("Home on `{}` was not updated: {why}", outcome.host)
    })
}

/// Every requested row failed with `why`, nothing ran.
pub(super) fn refused_apply(
    server_ids: &[String],
    runtime_ids: &[String],
    why: &str,
) -> FleetUpdateApplyResult {
    let failed = |id: &String| FleetApplyItemResult {
        id: id.clone(),
        host: "local".to_owned(),
        target: id
            .split_once(':')
            .map_or(id.as_str(), |(_, t)| t)
            .to_owned(),
        status: FleetApplyItemStatus::Failed,
        from_version: None,
        to_version: None,
        open_codex_role: None,
        error: Some(why.to_owned()),
        waiting: None,
    };
    let servers: Vec<_> = server_ids.iter().map(failed).collect();
    let runtimes: Vec<_> = runtime_ids.iter().map(failed).collect();
    FleetUpdateApplyResult {
        open_codex_order_enforced: true,
        failed: u32::try_from(servers.len() + runtimes.len()).unwrap_or(u32::MAX),
        servers,
        runtimes,
        succeeded: 0,
        skipped: 0,
    }
}

/// A snapshot with no rows (no check has recorded one).
pub(super) fn empty_snapshot() -> CachedFleetSnapshot {
    CachedFleetSnapshot {
        check_result: FleetUpdateCheckResult {
            checked_at: crate::util::now_rfc3339(),
            checking_more: false,
            app_and_servers: Vec::new(),
            runtimes: Vec::new(),
            timed_out_hosts: Vec::new(),
            errors: Vec::new(),
            auto_update: Vec::new(),
        },
        server_targets: HashMap::new(),
        runtime_targets: HashMap::new(),
        self_applying: HashSet::new(),
    }
}

/// Whether an apply waits for idle machines (#4750).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Gate {
    /// The Update dialog's apply: rows on a machine where threads work (or that cannot be read) wait.
    Idle,
    /// A person's "Force update now": everything runs, and this machine's server restart does not
    /// wait for working threads either.
    Forced,
    /// An automatic round, which holds this machine idle and checks its Children itself.
    Automatic,
}

impl Gate {
    pub(super) fn from_force(force: bool) -> Self {
        if force { Self::Forced } else { Self::Idle }
    }
}

/// Why a machine's rows wait, worded for the person ([FleetApplyWaiting] says it for clients).
pub(super) fn waiting_message(target: &FleetTarget, wait: &FleetApplyWaiting) -> String {
    let machine = &target.machine_label;
    match (&wait.reason, wait.busy_threads) {
        (FleetApplyWaitReason::Busy, Some(n)) => format!(
            "{n} thread{} working on {machine}, so this update waits until it is idle; Force update now runs it anyway (those threads may be interrupted)",
            if n == 1 { " is" } else { "s are" }
        ),
        (FleetApplyWaitReason::Busy, None) => format!(
            "threads are working on {machine}, so this update waits until it is idle; Force update now runs it anyway (those threads may be interrupted)"
        ),
        _ => format!(
            "GOAT could not read whether threads are working on {machine}, so this update waits; Force update now runs it anyway (threads there may be interrupted)"
        ),
    }
}

pub(super) fn waiting_server_result(
    entry: &FleetServerUpdateEntry,
    target: &FleetTarget,
    wait: FleetApplyWaiting,
) -> FleetApplyItemResult {
    FleetApplyItemResult {
        id: entry.id.clone(),
        host: entry.host.clone(),
        target: server_kind_target_name(entry.kind).to_string(),
        status: FleetApplyItemStatus::Skipped,
        from_version: entry.current_version.clone(),
        to_version: None,
        open_codex_role: None,
        error: Some(waiting_message(target, &wait)),
        waiting: Some(wait),
    }
}

pub(super) fn waiting_runtime_result(
    entry: &FleetRuntimeUpdateEntry,
    target: &FleetTarget,
    wait: FleetApplyWaiting,
) -> FleetApplyItemResult {
    FleetApplyItemResult {
        id: entry.id.clone(),
        host: entry.host.clone(),
        target: entry.runtime.clone(),
        status: FleetApplyItemStatus::Skipped,
        from_version: entry.current_version.clone(),
        to_version: None,
        open_codex_role: entry.open_codex_role,
        error: Some(waiting_message(target, &wait)),
        waiting: Some(wait),
    }
}

impl FleetUpdater {
    /// The machines whose selected rows wait (#4750), by target id, and the admission hold on this
    /// machine while its own rows run. Nothing waits for a forced or automatic apply, or without an
    /// [ActivityReader] (tests); a forced apply still closes this machine's admission while its rows
    /// run (#4768), and an automatic round holds its own. A Pen member that applies its own rows (`self_applying`) is left to
    /// fence itself: it holds its own admission, and one too old to do that is never sent an unforced
    /// apply (MESH_CAP_FLEET_UPDATE_IDLE_GATE), so reading its status here would only add a race.
    pub(super) async fn activity_gate(
        &self,
        snapshot: &CachedFleetSnapshot,
        server_ids: &[String],
        runtime_ids: &[String],
        mode: ApplyMode,
        gate: Gate,
        self_applying: &(dyn Fn(&FleetTarget) -> bool + Sync),
    ) -> (
        HashMap<String, FleetApplyWaiting>,
        Vec<Box<dyn Send + Sync>>,
    ) {
        let mut waiting = HashMap::new();
        let mut holds: Vec<Box<dyn Send + Sync>> = Vec::new();
        let Some(activity) = self
            .activity
            .get()
            .cloned()
            .filter(|_| gate != Gate::Automatic)
        else {
            return (waiting, holds);
        };
        let mut targets: Vec<FleetTarget> = Vec::new();
        let servers = server_ids
            .iter()
            .filter_map(|id| resolve_server_entry(snapshot, id).map(|(_, t)| t));
        let runtimes = runtime_ids
            .iter()
            .filter_map(|id| resolve_runtime_entry(snapshot, id).map(|(_, t)| t));
        for target in servers.chain(runtimes) {
            if mode.reaches(target)
                && !self_applying(target)
                && !targets.iter().any(|t| t.id == target.id)
            {
                targets.push(target.clone());
            }
        }
        if gate == Gate::Forced {
            // A person's forced apply waits for nobody, but no new run may start here under it: its
            // restart would cut that run (#4768). Held through settling like the idle hold.
            if targets.iter().any(|t| t.is_local)
                && let Some(hold) = activity.hold_local_now()
            {
                holds.push(hold);
            }
            return (waiting, holds);
        }
        for target in targets {
            let wait = if target.is_local {
                match activity.hold_local() {
                    Some(hold) => {
                        holds.push(hold);
                        None
                    }
                    None => Some(FleetApplyWaiting {
                        reason: FleetApplyWaitReasonKnown::Busy.into(),
                        busy_threads: activity.local_busy().filter(|n| *n > 0),
                    }),
                }
            } else {
                match activity.machine_busy(&target.id).await {
                    Some(0) => None,
                    Some(n) => Some(FleetApplyWaiting {
                        reason: FleetApplyWaitReasonKnown::Busy.into(),
                        busy_threads: Some(n),
                    }),
                    None => Some(FleetApplyWaiting {
                        reason: FleetApplyWaitReasonKnown::ActivityUnknown.into(),
                        busy_threads: None,
                    }),
                }
            };
            if let Some(wait) = wait {
                waiting.insert(target.id.clone(), wait);
            }
        }
        (waiting, holds)
    }
}
