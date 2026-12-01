use goat2_contracts::{
    ClientFrame, CommandValue, HostFrame, UsageLedgerAggregate, UsageLedgerBucket,
    UsageLedgerDailyRow, UsageLedgerModelRow, UsageLedgerProvider, UsageLedgerProviderRow,
    UsageLedgerSessionRow, UsageLedgerSnapshot, UsageLedgerWindow,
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
    assert_eq!(
        serde_json::from_value::<HostFrame>(cmd_val).unwrap(),
        cmd_res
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
