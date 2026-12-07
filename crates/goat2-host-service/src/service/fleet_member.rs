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

use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::fleet_update::{
    FleetHostError, FleetHostErrorReasonKnown, FleetRuntimeUpdateEntry, FleetServerUpdateEntry,
    FleetUpdateCheckResult,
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
    /// The member's GOAT 2 does not offer the report (older than #4264).
    TooOld,
    /// No answer within the wait; `relayed` when the link goes through the Pen relay.
    NoAnswer { relayed: bool },
    /// The member could not be asked (offline, Pen link down, refused).
    Unreachable(String),
}

/// Reaches Pen members' own hosts (implemented by the host; tests fake it).
#[async_trait]
pub trait MemberReader: Send + Sync + 'static {
    /// The member's OS as its host last published it over Pen, when known.
    fn platform(&self, target: &FleetTarget) -> Option<String>;
    /// Asks the member's host for its update report, waiting at most `wait`.
    async fn report(
        &self,
        target: &FleetTarget,
        include_runtimes: bool,
        wait: Duration,
    ) -> MemberReport;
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
}

pub(super) async fn probe_member(
    backend: &dyn FleetBackend,
    reader: &dyn MemberReader,
    target: &FleetTarget,
    include_runtimes: bool,
    timing: MemberTiming,
) -> TargetProbeOutcome {
    let ask = reader.report(target, include_runtimes, timing.wait);
    if reader.platform(target).is_some_and(|p| is_windows(&p)) {
        // SSH cannot check or update a Windows machine (no sh there): its report is all there is.
        return match ask.await {
            MemberReport::NotMember => probe_single_target(backend, target, include_runtimes).await,
            report => from_report(target, report, &NotFromHere::Windows, timing),
        };
    }
    let ssh_deadline = tokio::time::Instant::now() + timing.ssh_budget;
    let ssh = probe_single_target(backend, target, include_runtimes);
    tokio::pin!(ask);
    tokio::pin!(ssh);
    let mut ssh_done = None;
    let report = loop {
        tokio::select! {
            report = &mut ask => break report,
            done = &mut ssh, if ssh_done.is_none() => ssh_done = Some(done),
        }
    };
    if let MemberReport::Answered(result) = &report
        && reports_windows(result)
    {
        return answered(target, result.clone(), &NotFromHere::Windows, None);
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
                servers, errors, ..
            }),
            MemberReport::Answered(result),
        ) if include_runtimes && !errors.is_empty() => {
            let detail = errors[0].error.clone();
            return answered(target, result, &NotFromHere::NoSsh(detail), Some(servers));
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
        NotFromHere::Windows => String::new(),
        NotFromHere::NoSsh(detail) => format!(" SSH did not reach it either: {detail}."),
    };
    match report {
        MemberReport::Answered(result) => answered(target, result, why, None),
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

/// The member's own rows, keyed to this fleet target; updates there are applied on that machine.
/// `ssh_servers`: the server rows SSH read (updatable from here), shown instead of the member's own.
fn answered(
    target: &FleetTarget,
    result: FleetUpdateCheckResult,
    why: &NotFromHere,
    ssh_servers: Option<Vec<FleetServerUpdateEntry>>,
) -> TargetProbeOutcome {
    let mut blocked = false;
    let mut block = |selectable: &mut bool, update_available: bool, reason: &mut Option<String>| {
        if *selectable && update_available {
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
    if blocked {
        let error = match why {
            NotFromHere::Windows => format!(
                "{name} runs Windows, so GOAT updates it on that machine: open GOAT 2 on {name} and choose Update there, or keep automatic updates on."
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

#[cfg(test)]
#[path = "fleet_member_tests.rs"]
mod tests;
