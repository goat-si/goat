//! Unit tests for the fleet merge: hourly rows, session counts and scoped fleet answers.

use goat2_contracts::{UsageLedgerProvider as Provider, UsageLedgerWindow as Window};

use super::*;
use crate::providers::usage_ledger::service::{MAX_WIRE_DAYS, empty_wire_snapshot};

fn agg(tokens: u64, cost: f64) -> WireAggregate {
    WireAggregate {
        event_count: 1,
        input_tokens: tokens,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        output_tokens: 0,
        reasoning_tokens: 0,
        total_tokens: tokens,
        cache_hit_rate: 0.0,
        estimated_cost_usd: cost,
        reported_cost_usd: None,
        effective_cost_usd: cost,
        priced_event_count: 1,
        unpriced_event_count: 0,
    }
}

fn day(day: &str, tokens: u64, sessions: Option<u64>) -> WireDailyRow {
    WireDailyRow {
        day: day.to_owned(),
        provider: Provider::Codex,
        session_count: sessions,
        aggregate: agg(tokens, 0.5),
    }
}

fn hour(hour: &str, tokens: u64, sessions: u64) -> WireHourlyRow {
    WireHourlyRow {
        hour: hour.to_owned(),
        provider: Provider::Codex,
        session_count: sessions,
        aggregate: agg(tokens, 0.25),
    }
}

fn snapshot(
    generated_at: &str,
    tokens: u64,
    days: Vec<WireDailyRow>,
    hours: Vec<WireHourlyRow>,
) -> WireSnapshot {
    let mut snap = empty_wire_snapshot();
    snap.generated_at = generated_at.to_owned();
    snap.today.totals = agg(tokens, 1.0);
    snap.today.by_hour = hours;
    snap.all.totals = agg(tokens, 1.0);
    snap.all.by_day = days;
    snap
}

fn machine(node: &str, name: &str) -> MachineRef {
    MachineRef {
        node_id: node.to_owned(),
        name: name.to_owned(),
    }
}

#[test]
fn merge_sums_hours_and_session_counts_and_drops_unknown_counts() {
    let a = snapshot(
        "2026-12-01T10:00:00Z",
        10,
        vec![
            day("2026-11-30", 10, Some(2)),
            day("2026-12-01", 5, Some(1)),
        ],
        vec![hour("2026-12-01T09", 7, 2)],
    );
    let b = snapshot(
        "2026-12-01T10:00:00Z",
        20,
        vec![day("2026-11-30", 20, Some(3)), day("2026-12-01", 1, None)],
        vec![hour("2026-12-01T09", 3, 1), hour("2026-12-01T08", 4, 1)],
    );
    let merged = merge_wire_snapshots("now".to_owned(), &[&a, &b]);

    let hours: Vec<(&str, u64, u64)> = merged
        .today
        .by_hour
        .iter()
        .map(|row| {
            (
                row.hour.as_str(),
                row.session_count,
                row.aggregate.total_tokens,
            )
        })
        .collect();
    assert_eq!(
        hours,
        vec![("2026-12-01T08", 1, 4), ("2026-12-01T09", 3, 10)]
    );

    let days: Vec<(&str, Option<u64>, u64)> = merged
        .all
        .by_day
        .iter()
        .map(|row| {
            (
                row.day.as_str(),
                row.session_count,
                row.aggregate.total_tokens,
            )
        })
        .collect();
    // An older host's row without a count makes the merged count unknown, never an undercount.
    assert_eq!(
        days,
        vec![("2026-11-30", Some(5), 30), ("2026-12-01", None, 6)]
    );
    assert_eq!(merged.all.totals.total_tokens, 30);
}

#[test]
fn wire_days_keep_the_latest_bounded_history() {
    let start = chrono::NaiveDate::from_ymd_opt(2023, 1, 1).expect("date");
    let mut rows = Vec::new();
    for offset in 0..(MAX_WIRE_DAYS as i64 + 10) {
        let d = (start + chrono::Duration::days(offset))
            .format("%Y-%m-%d")
            .to_string();
        rows.push(day(&d, 1, Some(1)));
        rows.push(WireDailyRow {
            provider: Provider::Claude,
            ..day(&d, 1, Some(1))
        });
    }
    let last = rows.last().map(|r| r.day.clone());
    let capped = cap_wire_days(rows);
    let mut distinct: Vec<&str> = capped.iter().map(|r| r.day.as_str()).collect();
    distinct.dedup();
    assert_eq!(distinct.len(), MAX_WIRE_DAYS);
    assert_eq!(capped.len(), MAX_WIRE_DAYS * 2);
    assert_eq!(capped.last().map(|r| r.day.clone()), last);
    assert_eq!(capped[0].day, "2023-01-11");
}

#[test]
fn scoped_ledger_reports_each_machine_and_merges_the_reporting_ones() {
    let local = snapshot(
        "2026-12-01T10:00:00Z",
        10,
        vec![day("2026-12-01", 10, Some(1))],
        vec![],
    );
    let studio = snapshot(
        "2026-12-01T09:59:00Z",
        30,
        vec![day("2026-12-01", 30, Some(2))],
        vec![],
    );
    let (merged, report) = build_scoped_ledger(
        "2026-12-01T10:00:01Z".to_owned(),
        vec![
            (
                machine("local", "zeta-here"),
                MachineLedgerAnswer::Reporting(Box::new(local)),
            ),
            (
                machine("n3", "old-laptop"),
                MachineLedgerAnswer::Unsupported(
                    "remote host does not advertise usage capability".to_owned(),
                ),
            ),
            (
                machine("n2", "Studio"),
                MachineLedgerAnswer::Reporting(Box::new(studio)),
            ),
            (
                machine("n4", "air"),
                MachineLedgerAnswer::Unreachable("remote host usage request\ntimed out".to_owned()),
            ),
        ],
        3,
    );
    assert_eq!(merged.all.totals.total_tokens, 40);
    assert_eq!(merged.all.by_day[0].session_count, Some(3));
    assert_eq!(merged.generated_at, "2026-12-01T10:00:01Z");

    let names: Vec<&str> = report
        .machines
        .iter()
        .map(|m| m.machine.name.as_str())
        .collect();
    // The connected host stays first; peers follow by name.
    assert_eq!(names, vec!["zeta-here", "air", "old-laptop", "Studio"]);
    let statuses: Vec<&UsageLedgerMachineStatus> =
        report.machines.iter().map(|m| &m.status).collect();
    assert_eq!(
        statuses,
        vec![
            &UsageLedgerMachineStatus::Reporting,
            &UsageLedgerMachineStatus::Unreachable,
            &UsageLedgerMachineStatus::Unsupported,
            &UsageLedgerMachineStatus::Reporting,
        ]
    );
    assert_eq!(
        report.machines[3]
            .totals
            .as_ref()
            .map(|t| t.all.total_tokens),
        Some(30)
    );
    assert_eq!(
        report.machines[3].generated_at.as_deref(),
        Some("2026-12-01T09:59:00Z")
    );
    assert!(report.machines[1].totals.is_none());
    // Details are one clean line.
    assert_eq!(
        report.machines[1].detail.as_deref(),
        Some("remote host usage request timed out")
    );
    assert_eq!(report.omitted_machines, 3);
}

#[test]
fn scoped_ledger_of_one_reporting_machine_passes_it_through_unchanged() {
    let only = snapshot(
        "2026-12-01T09:00:00Z",
        7,
        vec![day("2026-12-01", 7, Some(1))],
        vec![hour("2026-12-01T08", 7, 1)],
    );
    let (merged, report) = build_scoped_ledger(
        "later".to_owned(),
        vec![
            (
                machine("local", "here"),
                MachineLedgerAnswer::Reporting(Box::new(only.clone())),
            ),
            (
                machine("n2", "gone"),
                MachineLedgerAnswer::Unreachable("offline".to_owned()),
            ),
        ],
        0,
    );
    assert_eq!(merged, only);
    assert_eq!(report.machines.len(), 2);
    assert_eq!(merged.today.window, Window::Today);
}

#[test]
fn scoped_ledger_bounds_the_machine_list() {
    let many: Vec<(MachineRef, MachineLedgerAnswer)> = (0..40)
        .map(|i| {
            (
                machine(&format!("n{i:02}"), &format!("m{i:02}")),
                MachineLedgerAnswer::Unreachable("offline".to_owned()),
            )
        })
        .collect();
    let (merged, report) = build_scoped_ledger("t".to_owned(), many, 1);
    let cap = goat2_contracts::MAX_USAGE_LEDGER_SCOPE_MACHINES;
    assert_eq!(report.machines.len(), cap);
    assert_eq!(report.omitted_machines, 1 + 40 - cap as u64);
    // Nothing reported: an empty ledger, never another machine's numbers.
    assert_eq!(merged.all.totals.total_tokens, 0);
}

#[test]
fn merge_drops_hours_when_an_older_host_has_usage_but_no_hours() {
    let new = snapshot(
        "t",
        10,
        vec![day("2026-12-01", 10, Some(1))],
        vec![hour("2026-12-01T09", 10, 1)],
    );
    let old = snapshot("t", 20, vec![day("2026-12-01", 20, None)], vec![]);
    let idle_new = snapshot("t", 0, vec![], vec![]);
    // Totals cover both hosts, so hours from the newer one alone would undercount: none are sent.
    let mixed = merge_wire_snapshots("now".to_owned(), &[&new, &old]);
    assert_eq!(mixed.today.totals.total_tokens, 30);
    assert!(mixed.today.by_hour.is_empty());
    // A host with no usage today has no hours to send and does not make the rest partial.
    let complete = merge_wire_snapshots("now".to_owned(), &[&new, &idle_new]);
    assert_eq!(complete.today.by_hour.len(), 1);
}
