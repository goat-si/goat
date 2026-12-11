use goat2_contracts::{
    ClientFrame, CommandValue, HostFrame, MachineRef, UsageLedgerAggregate, UsageLedgerBucket,
    UsageLedgerDailyRow, UsageLedgerHourlyRow, UsageLedgerMachineReport, UsageLedgerMachineStatus,
    UsageLedgerModelRow, UsageLedgerProvider, UsageLedgerProviderRow, UsageLedgerScopeReport,
    UsageLedgerSessionRow, UsageLedgerSnapshot, UsageLedgerWindow, UsageLedgerWindowTotals,
};
use serde_json::json;

fn empty_agg() -> UsageLedgerAggregate {
    UsageLedgerAggregate {
        event_count: 0,
        input_tokens: 0,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        output_tokens: 0,
        reasoning_tokens: 0,
        total_tokens: 0,
        cache_hit_rate: 0.0,
        estimated_cost_usd: 0.0,
        reported_cost_usd: None,
        effective_cost_usd: 0.0,
        priced_event_count: 0,
        unpriced_event_count: 0,
    }
}

fn empty_bucket(window: UsageLedgerWindow) -> UsageLedgerBucket {
    UsageLedgerBucket {
        window,
        totals: empty_agg(),
        by_provider: Vec::new(),
        by_model: Vec::new(),
        by_day: Vec::new(),
        by_session: Vec::new(),
        by_hour: Vec::new(),
    }
}

fn sample_snapshot() -> UsageLedgerSnapshot {
    let agg = UsageLedgerAggregate {
        event_count: 1,
        input_tokens: 100,
        cache_read_tokens: 50,
        cache_write_tokens: 25,
        output_tokens: 40,
        reasoning_tokens: 10,
        total_tokens: 225,
        cache_hit_rate: 50.0 / 175.0,
        estimated_cost_usd: 0.004,
        reported_cost_usd: Some(0.005),
        effective_cost_usd: 0.005,
        priced_event_count: 1,
        unpriced_event_count: 0,
    };
    UsageLedgerSnapshot {
        generated_at: "2026-12-01T18:00:00Z".to_owned(),
        today: UsageLedgerBucket {
            window: UsageLedgerWindow::Today,
            totals: agg.clone(),
            by_provider: vec![UsageLedgerProviderRow {
                provider: UsageLedgerProvider::Codex,
                aggregate: agg.clone(),
            }],
            by_model: vec![UsageLedgerModelRow {
                provider: UsageLedgerProvider::Codex,
                model: "gpt-5.4".to_owned(),
                aggregate: agg.clone(),
            }],
            by_day: vec![UsageLedgerDailyRow {
                day: "2026-12-01".to_owned(),
                provider: UsageLedgerProvider::Codex,
                session_count: Some(1),
                aggregate: agg.clone(),
            }],
            by_hour: vec![UsageLedgerHourlyRow {
                hour: "2026-12-01T17".to_owned(),
                provider: UsageLedgerProvider::Codex,
                session_count: 1,
                aggregate: agg.clone(),
            }],
            by_session: vec![UsageLedgerSessionRow {
                provider: UsageLedgerProvider::Codex,
                session_id: "sess-1".to_owned(),
                models: vec!["gpt-5.4".to_owned()],
                first_seen: Some("2026-12-01T17:00:00Z".to_owned()),
                last_seen: Some("2026-12-01T17:10:00Z".to_owned()),
                aggregate: agg,
            }],
        },
        week_7d: empty_bucket(UsageLedgerWindow::Week7d),
        month_30d: empty_bucket(UsageLedgerWindow::Month30d),
        quarter_90d: Some(empty_bucket(UsageLedgerWindow::Quarter90d)),
        all: empty_bucket(UsageLedgerWindow::All),
    }
}

#[test]
fn usage_ledger_ws_frames_and_wire_names_round_trip() {
    let sub = ClientFrame::SubscribeUsage {
        sub_id: "usage-1".to_owned(),
    };
    let sub_val = serde_json::to_value(&sub).unwrap();
    assert_eq!(
        sub_val,
        json!({"type": "subscribe_usage", "subId": "usage-1"})
    );
    assert_eq!(serde_json::from_value::<ClientFrame>(sub_val).unwrap(), sub);

    let query = ClientFrame::QueryUsage {
        req_id: "req-1".to_owned(),
        refresh: Some(true),
        machine: None,
        fleet: None,
    };
    let query_val = serde_json::to_value(&query).unwrap();
    assert_eq!(
        query_val,
        json!({"type": "query_usage", "reqId": "req-1", "refresh": true})
    );
    assert_eq!(
        serde_json::from_value::<ClientFrame>(query_val).unwrap(),
        query
    );

    // Null refresh must be rejected (present_nonnull).
    assert!(
        serde_json::from_value::<ClientFrame>(
            json!({"type": "query_usage", "reqId": "req-1", "refresh": null})
        )
        .is_err()
    );

    let snap = sample_snapshot();
    let snap_val = serde_json::to_value(&snap).unwrap();
    assert!(snap_val.get("week7d").is_some());
    assert!(snap_val.get("month30d").is_some());
    assert!(snap_val.get("week_7d").is_none());
    assert!(snap_val.get("month_30d").is_none());

    let usage_frame = HostFrame::Usage {
        sub_id: "usage-1".to_owned(),
        snapshot: Box::new(snap.clone()),
    };
    let usage_val = serde_json::to_value(&usage_frame).unwrap();
    assert_eq!(usage_val["type"], json!("usage"));
    assert_eq!(usage_val["subId"], json!("usage-1"));
    assert_eq!(
        serde_json::from_value::<HostFrame>(usage_val).unwrap(),
        usage_frame
    );

    let cmd_res = HostFrame::CommandResult {
        req_id: "req-1".to_owned(),
        ok: true,
        value: Some(CommandValue {
            usage_ledger: Some(Box::new(snap)),
            ..CommandValue::default()
        }),
        error: None,
    };
    let cmd_val = serde_json::to_value(&cmd_res).unwrap();
    assert_eq!(cmd_val["type"], json!("command_result"));
    assert!(cmd_val["value"]["usageLedger"].is_object());
    assert!(cmd_val["value"].get("usageLedgerScope").is_none());
    assert_eq!(
        serde_json::from_value::<HostFrame>(cmd_val).unwrap(),
        cmd_res
    );
}

#[test]
fn usage_ledger_hourly_rows_and_session_counts_are_additive() {
    let snap = sample_snapshot();
    let val = serde_json::to_value(&snap).unwrap();
    assert_eq!(
        val["today"]["byHour"],
        json!([{
            "hour": "2026-12-01T17",
            "provider": "codex",
            "sessionCount": 1,
            "aggregate": serde_json::to_value(&snap.today.totals).unwrap(),
        }])
    );
    assert_eq!(val["today"]["byDay"][0]["sessionCount"], json!(1));
    // Empty hourly rows are omitted, so older readers see the same shape as before.
    assert!(val["week7d"].get("byHour").is_none());
    assert_eq!(
        serde_json::from_value::<UsageLedgerSnapshot>(val).unwrap(),
        snap
    );

    // A ledger from an older host (no byHour, no sessionCount) still reads.
    let mut legacy = serde_json::to_value(&snap).unwrap();
    legacy["today"].as_object_mut().unwrap().remove("byHour");
    legacy["today"]["byDay"][0]
        .as_object_mut()
        .unwrap()
        .remove("sessionCount");
    let read: UsageLedgerSnapshot = serde_json::from_value(legacy).unwrap();
    assert!(read.today.by_hour.is_empty());
    assert_eq!(read.today.by_day[0].session_count, None);
}

#[test]
fn scoped_query_usage_frames_and_scope_report_round_trip() {
    let machine = MachineRef {
        node_id: "node-b".to_owned(),
        name: "studio".to_owned(),
    };
    let query = ClientFrame::QueryUsage {
        req_id: "req-2".to_owned(),
        refresh: None,
        machine: Some(machine.clone()),
        fleet: None,
    };
    let query_val = serde_json::to_value(&query).unwrap();
    assert_eq!(
        query_val,
        json!({"type": "query_usage", "reqId": "req-2", "machine": {"nodeId": "node-b", "name": "studio"}})
    );
    assert_eq!(
        serde_json::from_value::<ClientFrame>(query_val).unwrap(),
        query
    );

    let fleet = ClientFrame::QueryUsage {
        req_id: "req-3".to_owned(),
        refresh: Some(false),
        machine: None,
        fleet: Some(true),
    };
    let fleet_val = serde_json::to_value(&fleet).unwrap();
    assert_eq!(fleet_val["fleet"], json!(true));
    assert_eq!(
        serde_json::from_value::<ClientFrame>(fleet_val).unwrap(),
        fleet
    );
    assert!(
        serde_json::from_value::<ClientFrame>(
            json!({"type": "query_usage", "reqId": "req-3", "fleet": null})
        )
        .is_err()
    );
    // A machine ref with extra keys is refused (closed shape).
    assert!(
        serde_json::from_value::<ClientFrame>(json!({
            "type": "query_usage", "reqId": "req-4",
            "machine": {"nodeId": "node-b", "name": "studio", "extra": 1}
        }))
        .is_err()
    );

    let snap = sample_snapshot();
    let totals = UsageLedgerWindowTotals {
        today: snap.today.totals.clone(),
        week_7d: snap.week_7d.totals.clone(),
        month_30d: snap.month_30d.totals.clone(),
        quarter_90d: None,
        all: snap.all.totals.clone(),
    };
    let scope = UsageLedgerScopeReport {
        machines: vec![
            UsageLedgerMachineReport {
                machine: machine.clone(),
                status: UsageLedgerMachineStatus::Reporting,
                generated_at: Some(snap.generated_at.clone()),
                totals: Some(totals),
                detail: None,
            },
            UsageLedgerMachineReport {
                machine: MachineRef {
                    node_id: "node-c".to_owned(),
                    name: "laptop".to_owned(),
                },
                status: UsageLedgerMachineStatus::Unreachable,
                generated_at: None,
                totals: None,
                detail: Some("remote host usage request timed out".to_owned()),
            },
        ],
        omitted_machines: 2,
    };
    let result = HostFrame::CommandResult {
        req_id: "req-2".to_owned(),
        ok: true,
        value: Some(CommandValue {
            usage_ledger: Some(Box::new(snap)),
            usage_ledger_scope: Some(Box::new(scope)),
            ..CommandValue::default()
        }),
        error: None,
    };
    let val = serde_json::to_value(&result).unwrap();
    let report = &val["value"]["usageLedgerScope"];
    assert_eq!(report["omittedMachines"], json!(2));
    assert_eq!(report["machines"][0]["status"], json!("reporting"));
    assert!(report["machines"][0]["totals"]["week7d"].is_object());
    assert!(report["machines"][0]["totals"].get("quarter90d").is_none());
    assert_eq!(report["machines"][1]["status"], json!("unreachable"));
    assert!(report["machines"][1].get("totals").is_none());
    assert_eq!(serde_json::from_value::<HostFrame>(val).unwrap(), result);

    // A status this build does not know survives as an unknown value.
    let future: UsageLedgerMachineStatus = serde_json::from_value(json!("paused")).unwrap();
    assert_eq!(
        future,
        UsageLedgerMachineStatus::Unknown("paused".to_owned())
    );
}

#[test]
fn usage_ledger_aggregate_rejects_negative_and_non_finite_values() {
    let mut bad_rate = empty_agg();
    bad_rate.cache_hit_rate = 1.5;
    assert!(serde_json::to_value(&bad_rate).is_err());

    let mut bad_cost = empty_agg();
    bad_cost.estimated_cost_usd = -0.01;
    assert!(serde_json::to_value(&bad_cost).is_err());

    let mut bad_nan = empty_agg();
    bad_nan.effective_cost_usd = f64::NAN;
    assert!(serde_json::to_value(&bad_nan).is_err());

    let mut bad_reported = empty_agg();
    bad_reported.reported_cost_usd = Some(-1.0);
    assert!(serde_json::to_value(&bad_reported).is_err());

    // Open enum preserves unknown future providers.
    let unknown: UsageLedgerProvider = serde_json::from_value(json!("future_provider")).unwrap();
    assert_eq!(
        unknown,
        UsageLedgerProvider::Unknown("future_provider".to_owned())
    );
}
