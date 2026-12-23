use super::*;
use goat2_contracts::{ProviderUsageWindow, ProviderWireUsage, UsageWindowKind};

fn provider(instance: &str, used: f64, checked_at: &str) -> FleetProviderUsage {
    FleetProviderUsage {
        instance_id: instance.into(),
        driver: "codex".into(),
        display_name: None,
        usage: ProviderWireUsage {
            provider_instance_id: instance.into(),
            checked_at: checked_at.into(),
            windows: vec![ProviderUsageWindow {
                id: "weekly".into(),
                kind: UsageWindowKind::Weekly,
                label: "Weekly".into(),
                model_ids: None,
                used_percent: used,
                resets_at: None,
                window_duration_mins: None,
                exhausted: None,
                observed_at: None,
            }],
            status: None,
            status_detail: None,
            account_key: None,
            account_label: None,
            route: None,
            credits: None,
            reset_credits: None,
        },
    }
}

fn machine(node: &str, providers: Vec<FleetProviderUsage>) -> Option<FleetMachineUsage> {
    machine_usage(
        MachineRef {
            node_id: node.into(),
            name: node.into(),
        },
        MachineState::Online,
        None,
        providers,
    )
}

#[test]
fn a_machine_without_readings_is_not_listed() {
    assert_eq!(machine("m", vec![]), None);
}

#[test]
fn providers_are_sorted_one_per_instance_and_capped() {
    let m = machine(
        "m",
        vec![
            provider("b", 1.0, "t"),
            provider("a", 2.0, "t"),
            provider("b", 3.0, "t"),
        ],
    )
    .unwrap();
    let ids: Vec<_> = m.providers.iter().map(|p| p.instance_id.as_str()).collect();
    assert_eq!(ids, ["a", "b"]);
    assert_eq!(m.providers[1].usage.windows[0].used_percent, 1.0);
    let many = machine(
        "m",
        (0..80)
            .map(|i| provider(&format!("p{i:03}"), 1.0, "t"))
            .collect(),
    )
    .unwrap();
    assert_eq!(many.providers.len(), MAX_FLEET_USAGE_PROVIDERS);
    assert_eq!(many.providers[63].instance_id, "p063");
}

/// 100 machines: an unchanged fleet sends nothing, one machine's new reading sends one machine,
/// a machine that loses its readings is removed.
#[test]
fn a_hundred_machines_diff_to_the_machines_that_changed() {
    let fleet = |changed: Option<usize>, dropped: Option<usize>| {
        by_node(
            (0..100)
                .filter(|i| Some(*i) != dropped)
                .filter_map(|i| {
                    let at = if Some(i) == changed { "t2" } else { "t1" };
                    machine(
                        &format!("node-{i:03}"),
                        (0..3)
                            .map(|p| provider(&format!("p{p}"), 10.0, at))
                            .collect(),
                    )
                })
                .collect(),
        )
    };
    let base = fleet(None, None);
    assert_eq!(base.len(), 100);
    assert_eq!(diff(&base, &fleet(None, None)), None);

    let (updated, removed) = diff(&base, &fleet(Some(42), None)).unwrap();
    assert_eq!(updated.len(), 1);
    assert_eq!(updated[0].machine.node_id, "node-042");
    assert!(removed.is_empty());

    // Review r1 P1: every machine read again (lastSeenAt moved, readings the same): no frame.
    let mut seen_again = fleet(None, None);
    for machine in seen_again.values_mut() {
        machine.last_seen_at = Some("2026-12-05T10:00:15Z".into());
    }
    assert_eq!(diff(&base, &seen_again), None);
    // A machine going offline is a change.
    let mut offline = fleet(None, None);
    offline.get_mut("node-003").unwrap().state = MachineState::Offline;
    assert_eq!(
        diff(&base, &offline).unwrap().0[0].machine.node_id,
        "node-003"
    );

    let (updated, removed) = diff(&base, &fleet(None, Some(7))).unwrap();
    assert!(updated.is_empty());
    assert_eq!(removed, ["node-007"]);
}
