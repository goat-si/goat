//! `subscribe_fleet_usage` reports limits per machine. Only the UI merges accounts by `accountKey`.

use std::collections::BTreeMap;

use goat2_contracts::{
    FleetMachineUsage, FleetProviderUsage, MAX_FLEET_USAGE_PROVIDERS, MachineRef, MachineState,
};

/// Keep the first reading per instance, sorted by ID and capped at [MAX_FLEET_USAGE_PROVIDERS].
/// Omit machines without readings.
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

/// Ignore `lastSeenAt` for equality so idle polls send no frame. Deltas still carry
/// the latest timestamp for changed machines and list removed IDs in node order.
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
