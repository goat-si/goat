//! Every machine's provider limits (lane goat2_p6_fleet_usage, docs/lanes/goat2_p6_fleet_usage.md):
//! the per-machine projection `subscribe_fleet_usage` serves and the delta between two of them.
//! Pure: the host feeds it the machines' last statuses; merging accounts is the UI's (by
//! `ProviderWireUsage.accountKey` only).

use std::collections::BTreeMap;

use goat2_contracts::{
    FleetMachineUsage, FleetProviderUsage, MAX_FLEET_USAGE_PROVIDERS, MachineRef, MachineState,
};

/// One machine's entry: its providers that have a reading, sorted by instance id, one per instance
/// (the first wins), at most [MAX_FLEET_USAGE_PROVIDERS]. None when no provider has a reading, so a
/// machine without limits is not listed.
pub fn machine_usage(
    machine: MachineRef,
    state: MachineState,
    last_seen_at: Option<String>,
    providers: impl IntoIterator<Item = FleetProviderUsage>,
) -> Option<FleetMachineUsage> {
    let mut by_instance = BTreeMap::new();
    for provider in providers {
        by_instance
            .entry(provider.instance_id.clone())
            .or_insert(provider);
    }
    if by_instance.is_empty() {
        return None;
    }
    Some(FleetMachineUsage {
        machine,
        state,
        last_seen_at,
        providers: by_instance
            .into_values()
            .take(MAX_FLEET_USAGE_PROVIDERS)
            .collect(),
    })
}

/// Machines keyed by node id, the shape the feed keeps between frames.
pub fn by_node(machines: Vec<FleetMachineUsage>) -> BTreeMap<String, FleetMachineUsage> {
    machines
        .into_iter()
        .map(|m| (m.machine.node_id.clone(), m))
        .collect()
}

/// What a `fleet_usage_delta` carries from `prev` to `next`: the machines that are new or whose
/// readings, name or state differ (whole, with their latest `lastSeenAt`), and the node ids that
/// left, both sorted by node id. None when nothing changed. `lastSeenAt` alone moves on every
/// 15 s status read and is no change, so an idle fleet sends no frame however often it is read.
fn same_readings(a: &FleetMachineUsage, b: &FleetMachineUsage) -> bool {
    a.machine == b.machine && a.state == b.state && a.providers == b.providers
}

pub fn diff(
    prev: &BTreeMap<String, FleetMachineUsage>,
    next: &BTreeMap<String, FleetMachineUsage>,
) -> Option<(Vec<FleetMachineUsage>, Vec<String>)> {
    let updated: Vec<FleetMachineUsage> = next
        .iter()
        .filter(|(node, machine)| {
            !prev
                .get(*node)
                .is_some_and(|before| same_readings(before, machine))
        })
        .map(|(_, machine)| machine.clone())
        .collect();
    let removed: Vec<String> = prev
        .keys()
        .filter(|node| !next.contains_key(*node))
        .cloned()
        .collect();
    (!updated.is_empty() || !removed.is_empty()).then_some((updated, removed))
}

#[cfg(test)]
mod tests;
