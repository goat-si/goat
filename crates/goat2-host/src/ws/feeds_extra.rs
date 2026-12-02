//! Projects, host status, storage cleanup, phones, and fleet subscription feeds.

use std::{collections::BTreeMap, sync::Arc};

use crate::api::WsHost;
use goat2_contracts::HostFrame;

use super::framing::{Tx, error, send};

/// `subscribe_projects` (C5-2c): the whole list of live projects at once, then again after every change.
pub(super) async fn projects(
    mut rx: tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>,
    tx: Tx,
    sub_id: String,
) {
    loop {
        let projects = rx.borrow_and_update().clone();
        send(
            &tx.unbounded(),
            HostFrame::Projects {
                sub_id: sub_id.clone(),
                projects,
            },
        );
        if rx.changed().await.is_err() {
            return;
        }
    }
}

/// The whole host status at subscribe and after every change (lane C's host_status; never
/// stored). Changes coalesce: a burst of admission changes sends the latest value once.
pub(super) async fn host_status(
    host: Arc<dyn WsHost>,
    mut rx: tokio::sync::watch::Receiver<u64>,
    tx: Tx,
    sub_id: String,
) {
    let mut last = None;
    loop {
        rx.borrow_and_update();
        if let Some(value) = host.host_status()
            && last.as_ref() != Some(&value)
        {
            send(
                &tx,
                HostFrame::HostStatus {
                    sub_id: sub_id.clone(),
                    pressure: value.pressure.clone(),
                    disk: value.disk.clone(),
                    admission: value.admission.clone(),
                    // R-D phones: set once this host serves phones (slices 3-4); until then R-E's controls stay Planned
                    phones: None,
                    // v1 KeepAwake.ts:27: capability depends on the host platform.
                    keep_awake_while_agents_work: crate::keep_awake::supports_keep_awake(
                        std::env::consts::OS,
                    ),
                    // C5-47: true when this host runs the real computer-use engine.
                    computer_use_apps: host.serves_computer_use_apps(),
                    // G37: true when this host answers zero-prompt list_desktop_apps.
                    desktop_apps: host.serves_desktop_apps(),
                    // C5-38: where the host answers computer_use_permissions (crate::cua::status).
                    computer_use_permissions: host.serves_computer_use_permissions(),
                    // C5-44: macOS, relay served and a desktop that listed "permission_guide"
                    // attached (attach and detach wake this feed).
                    computer_use_permission_guide: host
                        .screen_relay()
                        .is_some_and(|relay| relay.serves_permission_guide()),
                    // P3-S: the desktop attaches only when this host serves the relay (the switch).
                    screen_relay: host.screen_relay().is_some_and(|relay| relay.serves()),
                    screen_relay_ready: value.screen_relay_ready,
                    // P3-G: forge/PR capability switch (true when this host has a forge service).
                    forge: host.serves_forge(),
                },
            );
            last = Some(value);
        }
        if rx.changed().await.is_err() {
            return;
        }
    }
}

/// C5-37 storage cleanup (v1 `server.getStorageCleanupReport`, a stream of the latest report or
/// null): the report on subscribe (absent until a run finishes) and again on every change.
pub(super) async fn storage_cleanup_feed(
    mut rx: tokio::sync::watch::Receiver<
        Option<std::sync::Arc<goat2_contracts::storage_cleanup::StorageCleanupReport>>,
    >,
    tx: Tx,
    sub_id: String,
) {
    loop {
        let report = rx.borrow_and_update().clone();
        send(
            &tx,
            HostFrame::StorageCleanupReport {
                sub_id: sub_id.clone(),
                report: report.map(|r| (*r).clone()),
            },
        );
        if rx.changed().await.is_err() {
            return;
        }
    }
}

/// This machine's phones (R-D phones slice 3b): the whole list on subscribe and on every change, then a
/// phone_pairing for every pairing still waiting (so a reconnect mid-pairing shows it again, R-E), then each
/// pairing as it starts and ends. Local UI socket only (the peer router refuses the frame; the phone router never
/// allows it).
pub(super) async fn phones_feed(phones: Arc<crate::phones::Phones>, tx: Tx, sub_id: String) {
    use crate::phones::{PairingEvent, PairingView};
    let pairing = |v: PairingView| HostFrame::PhonePairing {
        sub_id: sub_id.clone(),
        pairing_id: v.pairing_id,
        invite_id: v.invite_id,
        code: v.code,
        name: v.name,
        platform: v.platform,
        expires_at: v.expires_at,
    };
    let mut rx = phones.subscribe();
    // before the snapshot of the waiting pairings, so none starts or ends unseen in between
    let mut events = phones.pairing_events();
    let mut shown = std::collections::BTreeSet::new();
    let rows = rx.borrow_and_update().clone();
    send(
        &tx,
        HostFrame::Phones {
            sub_id: sub_id.clone(),
            phones: rows,
        },
    );
    for view in phones.waiting() {
        shown.insert(view.pairing_id.clone());
        send(&tx, pairing(view));
    }
    loop {
        tokio::select! {
            changed = rx.changed() => {
                if changed.is_err() {
                    return;
                }
                let rows = rx.borrow_and_update().clone();
                send(&tx, HostFrame::Phones { sub_id: sub_id.clone(), phones: rows });
            }
            event = events.recv() => match event {
                Ok(PairingEvent::Started(view)) => {
                    if shown.insert(view.pairing_id.clone()) {
                        send(&tx, pairing(view));
                    }
                }
                Ok(PairingEvent::Ended { pairing_id, outcome }) => {
                    shown.remove(&pairing_id);
                    send(&tx, HostFrame::PhonePairingEnded { sub_id: sub_id.clone(), pairing_id, outcome });
                }
                // fell behind: show what waits now; one shown that no longer waits has ended (how is not known
                // any more, and the list feed shows an accepted phone)
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    let waiting = phones.waiting();
                    let gone: Vec<String> = shown
                        .iter()
                        .filter(|id| !waiting.iter().any(|v| &v.pairing_id == *id))
                        .cloned()
                        .collect();
                    for pairing_id in gone {
                        shown.remove(&pairing_id);
                        send(&tx, HostFrame::PhonePairingEnded {
                            sub_id: sub_id.clone(),
                            pairing_id,
                            outcome: goat2_contracts::PhonePairingOutcome::Expired,
                        });
                    }
                    for view in waiting {
                        if shown.insert(view.pairing_id.clone()) {
                            send(&tx, pairing(view));
                        }
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            },
        }
    }
}

/// The whole fleet at subscribe and after every change (lane C's fleet frame; never stored).
/// Wakes with the host status (each machine reading and admission change); an unchanged
/// snapshot is not resent, so an idle machine costs one frame per changed reading.
pub(super) async fn fleet(
    host: Arc<dyn WsHost>,
    mut rx: tokio::sync::watch::Receiver<u64>,
    tx: Tx,
    sub_id: String,
) {
    let mut last = None;
    loop {
        rx.borrow_and_update();
        match host.fleet() {
            Some(Ok(snapshot)) if last.as_ref() != Some(&snapshot) => {
                send(
                    &tx,
                    HostFrame::Fleet {
                        sub_id: sub_id.clone(),
                        snapshot: snapshot.clone(),
                    },
                );
                last = Some(snapshot);
            }
            // The feed is off on this host: refuse once with the reason, as an unserved feed does.
            Some(Err(reason)) => {
                error(&tx, Some(sub_id), None, "not_available", &reason);
                return;
            }
            _ => {}
        }
        if rx.changed().await.is_err() {
            return;
        }
    }
}

/// Pure projection from a full [goat2_contracts::FleetSnapshot] to compact per-machine summaries
/// (sorted deterministically by `machine.node_id`) and the snapshot's alert count.
/// Unknown counts stay `None` (never fabricated as a measured 0).
pub(crate) fn project_fleet_summary(
    snapshot: &goat2_contracts::FleetSnapshot,
) -> (Vec<goat2_contracts::FleetMachineSummary>, u32) {
    let mut machines: Vec<goat2_contracts::FleetMachineSummary> = snapshot
        .machines
        .iter()
        .map(|m| {
            let running = m
                .work
                .as_ref()
                .map(|w| w.running)
                .or_else(|| m.sample.as_ref().map(|s| s.admission.running));
            let waiting = m
                .work
                .as_ref()
                .map(|w| w.attention)
                .or_else(|| m.sample.as_ref().map(|s| s.admission.waiting));
            let threads = m
                .work
                .as_ref()
                .map(|w| w.running.saturating_add(w.attention))
                .or_else(|| {
                    m.sample
                        .as_ref()
                        .map(|s| s.admission.running.saturating_add(s.admission.waiting))
                });
            let agents = m.work.as_ref().map(|w| w.agents.len() as u32);
            let cached = m.cached.filter(|c| *c);
            goat2_contracts::FleetMachineSummary {
                machine: m.status.machine.clone(),
                state: m.status.state.clone(),
                path: m.status.path.clone(),
                running,
                waiting,
                threads,
                agents,
                cached,
                last_seen_at: m.status.last_seen_at.clone(),
                version: m.status.version.clone(),
            }
        })
        .collect();
    machines.sort_by(|a, b| a.machine.node_id.cmp(&b.machine.node_id));
    (machines, snapshot.alerts.len() as u32)
}

/// Compare two compact machine summaries ignoring `last_seen_at` ticks alone so periodic
/// status refreshes that only bump the heartbeat timestamp never trigger spurious deltas.
fn summary_eq_for_delta(
    a: &goat2_contracts::FleetMachineSummary,
    b: &goat2_contracts::FleetMachineSummary,
) -> bool {
    a.machine == b.machine
        && a.state == b.state
        && a.path == b.path
        && a.running == b.running
        && a.waiting == b.waiting
        && a.threads == b.threads
        && a.agents == b.agents
        && a.cached == b.cached
        && a.version == b.version
}

/// Pure incremental diff between two compact fleet summaries. Returns `None` when nothing in the
/// compact summary changed (zero churn on telemetry-only or `lastSeenAt`-only ticks).
pub(crate) fn diff_fleet_summary(
    prev_machines: &BTreeMap<String, goat2_contracts::FleetMachineSummary>,
    prev_alert_count: u32,
    next_machines: &BTreeMap<String, goat2_contracts::FleetMachineSummary>,
    next_alert_count: u32,
) -> Option<(
    Vec<goat2_contracts::FleetMachineSummary>,
    Vec<String>,
    Option<u32>,
)> {
    let updated: Vec<goat2_contracts::FleetMachineSummary> = next_machines
        .iter()
        .filter(|(id, summary)| {
            prev_machines
                .get(*id)
                .is_none_or(|prev| !summary_eq_for_delta(prev, summary))
        })
        .map(|(_, summary)| summary.clone())
        .collect();
    let removed: Vec<String> = prev_machines
        .keys()
        .filter(|id| !next_machines.contains_key(*id))
        .cloned()
        .collect();
    let alert_count = (next_alert_count != prev_alert_count).then_some(next_alert_count);
    if updated.is_empty() && removed.is_empty() && alert_count.is_none() {
        None
    } else {
        Some((updated, removed, alert_count))
    }
}

/// Compact fleet feed (`subscribe_fleet_summary`): sends `fleet_summary` on the first snapshot,
/// then incremental `fleet_delta` frames only when a machine's summary fields, membership, or
/// alert count actually change.
pub(super) async fn fleet_summary(
    host: Arc<dyn WsHost>,
    mut rx: tokio::sync::watch::Receiver<u64>,
    tx: Tx,
    sub_id: String,
) {
    let mut state: Option<(
        BTreeMap<String, goat2_contracts::FleetMachineSummary>,
        u32,
        u64,
    )> = None;
    loop {
        rx.borrow_and_update();
        match host.fleet() {
            Some(Ok(snapshot)) => {
                let (machines, alert_count) = project_fleet_summary(&snapshot);
                let next_map: BTreeMap<String, goat2_contracts::FleetMachineSummary> = machines
                    .iter()
                    .cloned()
                    .map(|m| (m.machine.node_id.clone(), m))
                    .collect();
                match &mut state {
                    None => {
                        send(
                            &tx,
                            HostFrame::FleetSummary {
                                sub_id: sub_id.clone(),
                                seq: 1,
                                machines,
                                alert_count,
                            },
                        );
                        state = Some((next_map, alert_count, 1));
                    }
                    Some((prev_map, prev_alerts, seq)) => {
                        if let Some((updated, removed, delta_alert_count)) =
                            diff_fleet_summary(prev_map, *prev_alerts, &next_map, alert_count)
                        {
                            *seq = seq.saturating_add(1);
                            send(
                                &tx,
                                HostFrame::FleetDelta {
                                    sub_id: sub_id.clone(),
                                    seq: *seq,
                                    updated,
                                    removed,
                                    alert_count: delta_alert_count,
                                },
                            );
                            *prev_map = next_map;
                            *prev_alerts = alert_count;
                        }
                    }
                }
            }
            Some(Err(reason)) => {
                error(&tx, Some(sub_id), None, "not_available", &reason);
                return;
            }
            None => {}
        }
        if rx.changed().await.is_err() {
            return;
        }
    }
}
