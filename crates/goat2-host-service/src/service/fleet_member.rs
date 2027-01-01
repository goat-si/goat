//! Pen members answer the update check themselves (#4264).
//!
//! The Update dialog asks its own host for `fleet_update_check`; that host used to check every Pen
//! member by running POSIX shell scripts over `ssh <pen_proto>-<name>`. A Windows member has no `sh`,
//! and a member whose runtimes take long to answer (Windows installers, a cold Node start) or whose
//! Pen link goes through the relay ran into the 30 s bound with a bare "did not answer in 30 s".
//!
//! Now this host asks the member's own GOAT host over Pen (`fleet_update_report` on `/mesh/rpc`).
//! The member answers within [FleetUpdaterConfig::report_within] with what it already knows (its
//! server rows) and keeps probing its runtimes; the dialog keeps polling while `checking_more` and
//! the next ask gets them. The SSH probe still runs beside the report on a member that is not
//! Windows, because SSH is how this host applies updates there; when SSH does not reach it, the
//! member's own rows show, and its updates say to update on that machine. A member that cannot be
//! asked says why: an older GOAT 2, a slow relay, or no Pen route.
//!
//! A member that also applies its own updates over Pen (`fleet_update_apply`) is updated through its
//! host, Windows included: its rows stay as it marks them (selectable when it can update them), SSH is
//! never tried once it is known to, and [crate::service::fleet_updater::FleetUpdater::apply] sends it
//! its rows (`local:...`) in one request per machine, in the fleet's Hub and OpenCodex Home order.

use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::fleet_update::{
    FleetHostError, FleetHostErrorReasonKnown, FleetRuntimeUpdateEntry, FleetServerUpdateEntry,
    FleetUpdateApplyResult, FleetUpdateCheckResult,
};

use super::fleet_updater::{
    FleetBackend, FleetTarget, FleetUpdaterConfig, TargetProbeOutcome, probe_single_target,
    server_entry_id,
};

/// The row reason for an update that only that machine can apply; clients word it.
pub const UPDATE_ON_MACHINE: &str = "update_on_machine";

/// What a Pen member's own host answered when asked for its update report.
#[derive(Debug, Clone)]
pub enum MemberReport {
    /// Not a machine this host reaches over Pen: it is checked the old way (SSH).
    NotMember,
    /// The member's report of itself (its rows keyed `local`).
    Answered(FleetUpdateCheckResult),
    /// The member's report of itself; it also applies its own updates over Pen
    /// ([MemberReader::apply]), so its rows keep the member's own `selectable` and `reason`.
    AppliesItself(FleetUpdateCheckResult),
    /// The member's GOAT 2 does not offer the report (older than #4264).
    TooOld,
    /// No answer within the wait; `relayed` when the link goes through the Pen relay.
    NoAnswer { relayed: bool },
    /// The member could not be asked (offline, Pen link down, refused).
    Unreachable(String),
}

/// What a Pen member's own host answered when asked to apply some of its updates.
#[derive(Debug, Clone)]
pub enum MemberApply {
    /// Its apply result, keyed as it reports its rows (`local:server`, `local:<runtime>`).
    Applied(FleetUpdateApplyResult),
    /// Nothing ran there (it could not be asked, is too old, or refused before starting): why.
    NotRun(String),
    /// The request went out and no answer came back: the updates may have run there.
    Unknown(String),
    /// Nothing ran there because it cannot wait for its threads (an older GOAT 2) and the apply was not forced
    /// (#4750): why. Its rows wait as activity unknown.
    Waiting(String),
}

/// This machine's relationship to the Pen Hub. A pending binding cannot be dialed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FleetRole {
    Standalone,
    Hub,
    Child {
        hub_device_id: Option<String>,
        hub_node_id: String,
    },
}

/// Reaches Pen members' own hosts (implemented by the host; tests fake it).
#[async_trait]
pub trait MemberReader: Send + Sync + 'static {
    fn fleet_role(&self) -> FleetRole {
        FleetRole::Standalone
    }
    async fn hub_report(
        &self,
        _hub: &FleetTarget,
        _include_runtimes: bool,
        _force: bool,
        _wait: Duration,
    ) -> MemberReport {
        MemberReport::Unreachable("this machine cannot ask the Hub".into())
    }
    async fn hub_apply(
        &self,
        _hub: &FleetTarget,
        _server_ids: Vec<String>,
        _runtime_ids: Vec<String>,
        _wait: Duration,
        _force: bool,
    ) -> MemberApply {
        MemberApply::NotRun("this machine cannot ask the Hub to update".into())
    }

    /// The member's OS as its host last published it over Pen, when known.
    fn platform(&self, target: &FleetTarget) -> Option<String>;
    /// Whether the member's host said, when last asked, that it applies its own updates over Pen:
    /// then its check waits for its report before trying SSH.
    fn applies_itself(&self, target: &FleetTarget) -> bool {
        let _ = target;
        false
    }
    /// Asks the member's host for its update report, waiting at most `wait`.
    async fn report(
        &self,
        target: &FleetTarget,
        include_runtimes: bool,
        wait: Duration,
    ) -> MemberReport;
    /// Asks the member's host to apply its rows `server_ids` and `runtime_ids` (keyed `local:...`),
    /// waiting at most `wait` for its answer; `force` runs them even while threads work there
    /// (#4750), else that machine lets them wait for its threads.
    async fn apply(
        &self,
        target: &FleetTarget,
        server_ids: Vec<String>,
        runtime_ids: Vec<String>,
        wait: Duration,
        force: bool,
    ) -> MemberApply {
        let _ = (target, server_ids, runtime_ids, wait, force);
        MemberApply::NotRun("this machine cannot ask other machines to update".to_owned())
    }
}

/// The bounds a member's check runs under ([FleetUpdaterConfig]).
#[derive(Debug, Clone, Copy)]
pub struct MemberTiming {
    pub wait: Duration,
    pub ssh_budget: Duration,
}

impl MemberTiming {
    #[must_use]
    pub fn of(config: &FleetUpdaterConfig) -> Self {
        Self {
            wait: config.member_wait,
            ssh_budget: config.member_ssh_budget,
        }
    }
}

/// Whether an OS name (a host status platform or a fleet row platform) is Windows.
#[must_use]
pub fn is_windows(platform: &str) -> bool {
    let platform = platform.trim().to_ascii_lowercase();
    platform.starts_with("windows") || platform.starts_with("win32")
}

/// Why a member's rows came from its report and cannot be applied from here.
enum NotFromHere {
    Windows,
    NoSsh(String),
    NoSshRoute,
}

pub(super) async fn probe_member(
    backend: &dyn FleetBackend,
    reader: &dyn MemberReader,
    target: &FleetTarget,
    include_runtimes: bool,
    timing: MemberTiming,
) -> TargetProbeOutcome {
    let windows = reader.platform(target).is_some_and(|p| is_windows(&p));
    let ask = reader.report(target, include_runtimes, timing.wait);
    tokio::pin!(ask);
    // SSH cannot check or update a Windows machine (no sh there), and a member that applies its own
    // updates needs no SSH: either is asked first, and SSH starts only when the answer needs it.
    let first = if windows || reader.applies_itself(target) {
        Some((&mut ask).await)
    } else {
        None
    };
    match first {
        Some(MemberReport::AppliesItself(result)) => return answered(target, result, None, None),
        Some(MemberReport::NotMember) => {
            return probe_single_target(backend, target, include_runtimes).await;
        }
        Some(report) if windows => {
            return from_report(target, report, &NotFromHere::Windows, timing);
        }
        _ => {}
    }
    if !backend.ssh_route_configured(&target.host).await {
        let report = match first {
            Some(report) => report,
            None => ask.await,
        };
        return match report {
            MemberReport::NotMember => probe_single_target(backend, target, include_runtimes).await,
            MemberReport::Answered(result) if reports_windows(&result) => {
                answered(target, result, Some(&NotFromHere::Windows), None)
            }
            other => from_report(target, other, &NotFromHere::NoSshRoute, timing),
        };
    }
    let ssh_deadline = tokio::time::Instant::now() + timing.ssh_budget;
    let ssh = probe_single_target(backend, target, include_runtimes);
    tokio::pin!(ssh);
    let mut ssh_done = None;
    let report = match first {
        Some(report) => report,
        None => loop {
            tokio::select! {
                report = &mut ask => break report,
                done = &mut ssh, if ssh_done.is_none() => ssh_done = Some(done),
            }
        },
    };
    // It applies its own updates: its rows are all this machine needs (a running SSH probe is dropped).
    if let MemberReport::AppliesItself(result) = report {
        return answered(target, result, None, None);
    }
    if let MemberReport::Answered(result) = &report
        && reports_windows(result)
    {
        return answered(target, result.clone(), Some(&NotFromHere::Windows), None);
    }
    if matches!(report, MemberReport::NotMember) {
        // An SSH host: checked as before, under the check's own per-machine bound.
        return match ssh_done {
            Some(done) => done,
            None => ssh.await,
        };
    }
    let ssh = match ssh_done {
        Some(done) => Some(done),
        None => tokio::time::timeout_at(ssh_deadline, ssh).await.ok(),
    };
    let ssh_failure = match (ssh, report) {
        (
            Some(TargetProbeOutcome::Completed {
                servers, errors, ..
            }),
            report,
        ) if servers.is_empty() => (
            errors
                .first()
                .map_or_else(|| "it reported nothing".to_owned(), |e| e.error.clone()),
            report,
        ),
        // SSH reached the server but its runtime check failed: the server stays updatable from
        // here and the member's own runtime rows show (to update there).
        (
            Some(TargetProbeOutcome::Completed {
                servers,
                runtimes,
                errors,
                ..
            }),
            MemberReport::Answered(result),
        ) if include_runtimes && runtimes.is_empty() && !errors.is_empty() => {
            let detail = errors[0].error.clone();
            return answered(
                target,
                result,
                Some(&NotFromHere::NoSsh(detail)),
                Some(servers),
            );
        }
        (Some(outcome @ TargetProbeOutcome::Completed { .. }), _) => return outcome,
        (Some(TargetProbeOutcome::Error { error }), report) => (error.error, report),
        (
            Some(TargetProbeOutcome::TimedOut { .. } | TargetProbeOutcome::Slow { .. }) | None,
            report,
        ) => (
            format!("it did not finish in {} s", secs(timing.ssh_budget)),
            report,
        ),
    };
    let (detail, report) = ssh_failure;
    from_report(target, report, &NotFromHere::NoSsh(detail), timing)
}

fn from_report(
    target: &FleetTarget,
    report: MemberReport,
    why: &NotFromHere,
    timing: MemberTiming,
) -> TargetProbeOutcome {
    let name = &target.machine_label;
    let ssh = match why {
        NotFromHere::Windows | NotFromHere::NoSshRoute => String::new(),
        NotFromHere::NoSsh(detail) => format!(" SSH did not reach it either: {detail}."),
    };
    match report {
        MemberReport::Answered(result) => answered(target, result, Some(why), None),
        MemberReport::AppliesItself(result) => answered(target, result, None, None),
        MemberReport::NotMember => TargetProbeOutcome::Error {
            error: host_error(target, ssh.trim().to_owned(), None),
        },
        MemberReport::TooOld => TargetProbeOutcome::Error {
            error: host_error(
                target,
                format!(
                    "{name} runs an older GOAT 2 that cannot report its updates over Pen.{ssh} Update GOAT 2 on {name} itself (open GOAT 2 there and choose Update, or run `goat2 update` there), then check again."
                ),
                Some(FleetHostErrorReasonKnown::HostTooOld),
            ),
        },
        MemberReport::NoAnswer { relayed } => {
            let wait = secs(timing.wait);
            let (error, reason) = if relayed {
                (
                    format!(
                        "{name} is linked through the Pen relay and did not answer the update check in {wait} s; the relay may be slow.{ssh} Check again."
                    ),
                    FleetHostErrorReasonKnown::RelaySlow,
                )
            } else {
                (
                    format!(
                        "{name} did not answer the update check in {wait} s; GOAT 2 there may be busy or restarting.{ssh} Check again."
                    ),
                    FleetHostErrorReasonKnown::NoAnswer,
                )
            };
            TargetProbeOutcome::Slow {
                target: target.clone(),
                error: host_error(target, error, Some(reason)),
            }
        }
        MemberReport::Unreachable(detail) => TargetProbeOutcome::Error {
            error: host_error(
                target,
                format!("{name} cannot be reached over Pen: {detail}.{ssh}"),
                Some(FleetHostErrorReasonKnown::Unreachable),
            ),
        },
    }
}

/// The member's own rows, keyed to this fleet target. `why`: why its updates are applied on that
/// machine by hand; None when it applies them itself over Pen (its rows stay as it marks them).
/// `ssh_servers`: the server rows SSH read (updatable from here), shown instead of the member's own.
fn answered(
    target: &FleetTarget,
    result: FleetUpdateCheckResult,
    why: Option<&NotFromHere>,
    ssh_servers: Option<Vec<FleetServerUpdateEntry>>,
) -> TargetProbeOutcome {
    let applies_itself = why.is_none();
    let mut blocked = false;
    let mut block = |selectable: &mut bool, update_available: bool, reason: &mut Option<String>| {
        if !applies_itself && *selectable && update_available {
            *selectable = false;
            *reason = Some(UPDATE_ON_MACHINE.to_owned());
            blocked = true;
        }
    };
    let mut servers: Vec<FleetServerUpdateEntry> = Vec::new();
    let member_servers = if ssh_servers.is_some() {
        Vec::new()
    } else {
        result.app_and_servers
    };
    for mut entry in member_servers {
        if !entry.is_local {
            continue;
        }
        entry.id = server_entry_id(target, entry.kind);
        entry.host = target.host.clone();
        entry.machine_label = target.machine_label.clone();
        entry.is_local = false;
        block(
            &mut entry.selectable,
            entry.update_available,
            &mut entry.reason,
        );
        servers.push(entry);
    }
    servers.extend(ssh_servers.unwrap_or_default());
    let mut runtimes: Vec<FleetRuntimeUpdateEntry> = Vec::new();
    for mut entry in result.runtimes {
        if entry.host != "local" {
            continue;
        }
        entry.id = format!("{}:{}", target.id, entry.runtime);
        entry.host = target.host.clone();
        entry.machine_label = target.machine_label.clone();
        block(
            &mut entry.selectable,
            entry.update_available,
            &mut entry.reason,
        );
        runtimes.push(entry);
    }
    let name = &target.machine_label;
    let mut errors: Vec<FleetHostError> = result
        .errors
        .into_iter()
        .map(|mut error| {
            error.host = target.host.clone();
            error
        })
        .collect();
    if result.checking_more {
        errors.push(host_error(
            target,
            format!(
                "{name} answered with what it knows and is still checking its runtimes; they appear here when it finishes."
            ),
            Some(FleetHostErrorReasonKnown::StillChecking),
        ));
    }
    if let (true, Some(why)) = (blocked, why) {
        let error = match why {
            NotFromHere::Windows => format!(
                "{name} runs Windows, so GOAT updates it on that machine: open GOAT 2 on {name} and choose Update there, or keep automatic updates on."
            ),
            NotFromHere::NoSshRoute => format!(
                "GOAT cannot update {name} from here because this machine has no SSH route to it. Open GOAT 2 on {name} and choose Update there."
            ),
            NotFromHere::NoSsh(detail) => format!(
                "GOAT cannot update {name} from here because SSH did not reach it ({detail}). Open GOAT 2 on {name} and choose Update there."
            ),
        };
        errors.push(host_error(
            target,
            error,
            Some(FleetHostErrorReasonKnown::UpdateOnMachine),
        ));
    }
    TargetProbeOutcome::Completed {
        target: target.clone(),
        servers,
        runtimes,
        errors,
        partial: result.checking_more,
        applies_itself,
    }
}

fn reports_windows(result: &FleetUpdateCheckResult) -> bool {
    result
        .app_and_servers
        .iter()
        .any(|entry| entry.is_local && is_windows(&entry.platform))
}

fn host_error(
    target: &FleetTarget,
    error: String,
    reason: Option<FleetHostErrorReasonKnown>,
) -> FleetHostError {
    FleetHostError {
        host: target.host.clone(),
        error,
        reason: reason.map(Into::into),
    }
}

fn secs(duration: Duration) -> String {
    let secs = duration.as_secs_f64();
    if secs.fract() == 0.0 {
        format!("{secs:.0}")
    } else {
        format!("{secs:.1}")
    }
}

/// Last known apply capability per member. A missing answer does not undo an earlier report.
#[derive(Default)]
pub struct SelfApplying(std::sync::Mutex<std::collections::HashSet<String>>);
impl SelfApplying {
    pub fn contains(&self, id: &str) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(id)
    }
    pub fn observe(&self, id: &str, answer: &MemberReport) {
        let mut known = self.0.lock().unwrap_or_else(|e| e.into_inner());
        match answer {
            MemberReport::AppliesItself(_) => {
                known.insert(id.to_owned());
            }
            MemberReport::NotMember | MemberReport::Answered(_) | MemberReport::TooOld => {
                known.remove(id);
            }
            MemberReport::NoAnswer { .. } | MemberReport::Unreachable(_) => {}
        }
    }
}

type FleetAnswer = Result<Option<serde_json::Value>, String>;
fn refusal(reason: String) -> String {
    super::opencodex_child_sync::one_line(&format!("it refused: {reason}"))
}
impl MemberReport {
    pub fn from_response(answer: FleetAnswer, applies_itself: bool) -> Self {
        match answer {
            Err(why) => Self::Unreachable(refusal(why)),
            Ok(value) => match value.and_then(|v| serde_json::from_value(v).ok()) {
                Some(report) if applies_itself => Self::AppliesItself(report),
                Some(report) => Self::Answered(report),
                None => Self::Unreachable("it answered something this machine cannot read".into()),
            },
        }
    }
}
impl MemberApply {
    pub fn from_response(answer: FleetAnswer) -> Self {
        match answer {
            Err(why) => Self::NotRun(refusal(why)),
            Ok(value) => match value.and_then(|v| serde_json::from_value(v).ok()) {
                Some(result) => Self::Applied(result),
                None => Self::Unknown("it answered something this machine cannot read".into()),
            },
        }
    }
}

#[cfg(test)]
#[path = "fleet_member_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "fleet_member_apply_tests.rs"]
mod apply_tests;
