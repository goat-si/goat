//! Scoped usage ledger reads: `query_usage` with `machine` (another Pen-linked machine's CLI token and
//! cost ledger) or `fleet` (every reachable machine's, merged). The connected host reads its own
//! ledger as for a plain `query_usage` and its peers' over Pen 2 `/mesh/usage` (bounded fan-out,
//! per-peer cache: `PenLinks::fetch_fleet_usage`), then `build_scoped_ledger` merges the answers and
//! names every machine with its totals or why it is missing. Only compact aggregated ledgers cross
//! the mesh; no raw log line does.

use std::sync::Arc;

use chrono::{SecondsFormat, Utc};
use goat2_contracts::{MachineRef, UsageLedgerScopeReport, UsageLedgerSnapshot};

use crate::api::{CommandError, Reason, command_error};
use crate::pen_links::{PeerStatusError, PenLinks};
use crate::providers::usage_ledger::fleet::{MachineLedgerAnswer, build_scoped_ledger};

/// A scoped ledger and the report naming the machines it covers.
pub type ScopedUsageLedger = (UsageLedgerSnapshot, UsageLedgerScopeReport);

/// What one peer's `/mesh/usage` read means for the report. The texts are secret-free: the peer's
/// own error text is a transport reason, never a path or a token.
pub fn peer_answer(result: Result<UsageLedgerSnapshot, PeerStatusError>) -> MachineLedgerAnswer {
    match result {
        Ok(snapshot) => MachineLedgerAnswer::Reporting(Box::new(snapshot)),
        Err(PeerStatusError::Unsupported(why)) => MachineLedgerAnswer::Unsupported(why),
        Err(PeerStatusError::VersionMismatch) => MachineLedgerAnswer::Unsupported(
            "the machine runs a GOAT version this host cannot read usage from".to_owned(),
        ),
        Err(PeerStatusError::Unreachable(why)) => MachineLedgerAnswer::Unreachable(why),
        Err(PeerStatusError::NotFound) => {
            MachineLedgerAnswer::Unreachable("the machine is not connected".to_owned())
        }
        Err(PeerStatusError::IdentityMismatch) => MachineLedgerAnswer::Unreachable(
            "the machine did not pass Pen 2 identity verification".to_owned(),
        ),
        Err(PeerStatusError::Ambiguous) => {
            MachineLedgerAnswer::Unreachable("more than one machine has that id".to_owned())
        }
    }
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Answers a scoped `query_usage`. `machine`: that machine's ledger (this host's own when it names
/// this host); None: the fleet. `local` is this host's ledger read (None when it has none);
/// `links` the host's Pen links (None when Pen 2 is off, so every peer reads as unreachable).
pub async fn query_usage_scoped(
    links: Option<Arc<PenLinks>>,
    this_machine: Option<MachineRef>,
    local: impl std::future::Future<Output = Option<UsageLedgerSnapshot>>,
    machine: Option<MachineRef>,
    refresh: bool,
) -> Result<ScopedUsageLedger, CommandError> {
    let local_machine = this_machine.clone().unwrap_or_else(|| MachineRef {
        node_id: "local".to_owned(),
        name: goat2_fleet::label::machine_label(),
    });
    if let Some(target) = machine {
        if this_machine
            .as_ref()
            .is_some_and(|m| m.node_id == target.node_id)
        {
            let Some(snapshot) = local.await else {
                return Err(command_error(
                    Reason::NotAvailable,
                    "usage ledger is not available on this host",
                ));
            };
            let answer = MachineLedgerAnswer::Reporting(Box::new(snapshot));
            return Ok(build_scoped_ledger(now(), vec![(local_machine, answer)], 0));
        }
        let answer = match links {
            None => {
                MachineLedgerAnswer::Unreachable("Pen 2 is not running on this host".to_owned())
            }
            Some(links) => match links.resolve_host_target(&target.node_id) {
                Ok((pen_node_id, device_id)) if device_id == target.node_id => peer_answer(
                    links
                        .fetch_host_usage_cached(&pen_node_id, &device_id, refresh)
                        .await
                        .map(|usage| usage.snapshot),
                ),
                Ok(_) => peer_answer(Err(PeerStatusError::NotFound)),
                Err(err) => peer_answer(Err(err)),
            },
        };
        return Ok(build_scoped_ledger(now(), vec![(target, answer)], 0));
    }

    let local_answer = async {
        match local.await {
            Some(snapshot) => MachineLedgerAnswer::Reporting(Box::new(snapshot)),
            None => MachineLedgerAnswer::Unsupported(
                "usage ledger is not available on this host".to_owned(),
            ),
        }
    };
    let peers = async {
        match links {
            None => None,
            Some(links) => Some(
                links
                    .fetch_fleet_usage(&local_machine.node_id, refresh, |members| {
                        members.sort_by_cached_key(|m| m.2.to_lowercase())
                    })
                    .await,
            ),
        }
    };
    let (local_answer, peers) = tokio::join!(local_answer, peers);
    let mut machines = vec![(local_machine, local_answer)];
    let mut omitted = 0usize;
    if let Some(fanout) = peers {
        omitted = fanout.omitted;
        for (device_id, name, result) in fanout.answers {
            // A member that is disabled or left between listing and reading is not part of the fleet.
            if matches!(
                result,
                Err(PeerStatusError::NotFound | PeerStatusError::Ambiguous)
            ) {
                continue;
            }
            // The peer names itself in its answer; a failed read keeps the name the mesh knows.
            let machine = match &result {
                Ok(usage) => usage.machine.clone(),
                Err(_) => MachineRef {
                    node_id: device_id,
                    name,
                },
            };
            machines.push((machine, peer_answer(result.map(|usage| usage.snapshot))));
        }
    }
    Ok(build_scoped_ledger(now(), machines, omitted))
}
