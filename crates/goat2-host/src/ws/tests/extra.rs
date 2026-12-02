use super::*;

#[tokio::test]
async fn usage_ledger_ws_subscribe_query_and_mcp_environment_usage() {
    use crate::api::{Caller, EnvironmentUsageArgs, McpHost};
    use crate::providers::usage_ledger::UsageLedgerConfig;

    let dir = tempfile::tempdir().unwrap();
    let fake_home = dir.path().join("home");
    let sessions_dir = fake_home
        .join(".codex")
        .join("sessions")
        .join("2026")
        .join("12");
    std::fs::create_dir_all(&sessions_dir).unwrap();
    let now_ts = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    std::fs::write(
        sessions_dir.join("sess-ws.jsonl"),
        format!(
            "{{\"type\":\"turn_context\",\"timestamp\":\"{now_ts}\",\"payload\":{{\"model\":\"gpt-5.4\"}}}}\n\
             {{\"type\":\"event_msg\",\"timestamp\":\"{now_ts}\",\"payload\":{{\"type\":\"token_count\",\"info\":{{\"last_token_usage\":{{\"input_tokens\":300,\"cached_input_tokens\":100,\"output_tokens\":50,\"reasoning_output_tokens\":0,\"total_tokens\":450}}}}}}}}\n"
        ),
    )
    .unwrap();

    let (lane_store, _) = crate::store::LaneAStore::open_unsynced(dir.path()).unwrap();
    let store: Arc<dyn crate::store::ThreadStore> = Arc::new(lane_store);
    let mut opts = crate::core::HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "secret".into(),
        dir.path().display().to_string(),
    );
    opts.usage_ledger_config = Some(UsageLedgerConfig::new(
        &fake_home,
        Some(dir.path().to_path_buf()),
    ));
    let host = Arc::new(
        crate::core::Host::open_with_factories(
            opts,
            store,
            std::collections::BTreeMap::new(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap(),
    );
    host.start(&[]).await.unwrap();

    let app = router(host.clone());
    let listener = super::test_listener();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let url = format!("ws://{addr}/ws");

    let mut ws = connect(&url).await;

    // 1. subscribe_usage immediately delivers a Usage frame and then receives the scanned update.
    write(&mut ws, json!({"type": "subscribe_usage", "subId": "u1"})).await;
    let first = read_until(&mut ws, |f| f["type"] == "usage" && f["subId"] == "u1").await;
    let populated = if first["snapshot"]["all"]["totals"]["eventCount"]
        .as_u64()
        .unwrap_or(0)
        >= 1
    {
        first
    } else {
        read_until(&mut ws, |f| {
            f["type"] == "usage"
                && f["subId"] == "u1"
                && f["snapshot"]["all"]["totals"]["eventCount"]
                    .as_u64()
                    .unwrap_or(0)
                    >= 1
        })
        .await
    };
    assert_eq!(populated["snapshot"]["today"]["totals"]["totalTokens"], 350);
    assert_eq!(
        populated["snapshot"]["today"]["byDay"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // 2. query_usage with refresh: true picks up newly written session logs.
    std::fs::write(
        sessions_dir.join("sess-ws-2.jsonl"),
        format!(
            "{{\"type\":\"turn_context\",\"timestamp\":\"{now_ts}\",\"payload\":{{\"model\":\"gpt-5.4\"}}}}\n\
             {{\"type\":\"event_msg\",\"timestamp\":\"{now_ts}\",\"payload\":{{\"type\":\"token_count\",\"info\":{{\"last_token_usage\":{{\"input_tokens\":200,\"cached_input_tokens\":0,\"output_tokens\":50,\"reasoning_output_tokens\":0,\"total_tokens\":250}}}}}}}}\n"
        ),
    )
    .unwrap();
    write(
        &mut ws,
        json!({"type": "query_usage", "reqId": "q1", "refresh": true}),
    )
    .await;
    let res = read_until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "q1"
    })
    .await;
    assert_eq!(res["ok"], true, "{res}");
    assert_eq!(
        res["value"]["usageLedger"]["all"]["totals"]["eventCount"],
        2
    );
    assert_eq!(
        res["value"]["usageLedger"]["all"]["totals"]["totalTokens"],
        600
    );

    // 3. MCP environment.usage returns single window or full snapshot.
    let caller = Caller {
        thread_id: ThreadId::from("thr-test"),
        run_id: goat2_contracts::RunId::from("run-test"),
        process_generation: 1,
        kind: goat2_contracts::ThreadKind::User,
    };
    let single = host
        .environment_usage(
            &caller,
            EnvironmentUsageArgs {
                window: Some(goat2_contracts::UsageLedgerWindow::Today),
                refresh: Some(false),
                ..Default::default()
            },
        )
        .await;
    let single_val = serde_json::to_value(&single).unwrap();
    assert_eq!(single_val["status"], "ok");
    assert_eq!(single_val["value"]["window"], "today");
    assert_eq!(single_val["value"]["bucket"]["totals"]["totalTokens"], 600);

    let q90 = host
        .environment_usage(
            &caller,
            EnvironmentUsageArgs {
                window: Some(goat2_contracts::UsageLedgerWindow::Quarter90d),
                refresh: Some(false),
                ..Default::default()
            },
        )
        .await;
    let q90_val = serde_json::to_value(&q90).unwrap();
    assert_eq!(q90_val["status"], "ok");
    assert_eq!(q90_val["value"]["window"], "quarter90d");
    assert_eq!(q90_val["value"]["bucket"]["totals"]["totalTokens"], 600);

    let fleet_rollup = host
        .environment_usage(
            &caller,
            EnvironmentUsageArgs {
                window: Some(goat2_contracts::UsageLedgerWindow::Quarter90d),
                refresh: Some(false),
                fleet: Some(true),
                host: None,
            },
        )
        .await;
    let fleet_val = serde_json::to_value(&fleet_rollup).unwrap();
    assert_eq!(fleet_val["status"], "ok", "{fleet_val}");
    assert_eq!(fleet_val["value"]["reachableHosts"], 1);
    assert_eq!(fleet_val["value"]["unreachableHosts"], 0);
    assert_eq!(
        fleet_val["value"]["combinedBucket"]["totals"]["totalTokens"],
        600
    );

    let bad_combo = host
        .environment_usage(
            &caller,
            EnvironmentUsageArgs {
                window: None,
                refresh: None,
                fleet: Some(true),
                host: Some("local".to_owned()),
            },
        )
        .await;
    let bad_val = serde_json::to_value(&bad_combo).unwrap();
    assert_eq!(bad_val["status"], "error");
    assert_eq!(bad_val["error"]["code"], "invalid_request");
    assert_eq!(bad_val["error"]["reason"], "invalid_arguments");

    let full = host
        .environment_usage(
            &caller,
            EnvironmentUsageArgs {
                window: None,
                refresh: Some(false),
                ..Default::default()
            },
        )
        .await;
    let full_val = serde_json::to_value(&full).unwrap();
    assert_eq!(full_val["status"], "ok");
    assert_eq!(full_val["value"]["all"]["totals"]["totalTokens"], 600);
    assert!(full_val["value"]["week7d"].is_object());
    assert!(full_val["value"]["month30d"].is_object());
    assert!(full_val["value"]["quarter90d"].is_object());

    // 4. MCP host.diagnostics and authenticated GET /diagnostics wire read exposure.
    let mcp_diag = host
        .mcp_host_diagnostics(
            &caller,
            crate::api::HostDiagnosticsArgs {
                include_logs: Some(true),
                log_limit: Some(25),
                rescan_storage: Some(true),
                ..Default::default()
            },
        )
        .await;
    let mcp_diag_val = serde_json::to_value(&mcp_diag).unwrap();
    assert_eq!(mcp_diag_val["status"], "ok", "{mcp_diag_val}");
    assert!(mcp_diag_val["value"]["hostPid"].as_u64().unwrap_or(0) > 0);
    assert!(mcp_diag_val["value"]["storage"].is_object());
    assert!(
        mcp_diag_val["value"]["recentLogs"]
            .as_array()
            .is_some_and(|logs| !logs.is_empty()),
        "startup entry logged to host.jsonl: {mcp_diag_val}"
    );

    let diag_url = format!("http://{addr}/diagnostics?includeLogs=true&logLimit=10");
    let unauth = reqwest::Client::new().get(&diag_url).send().await.unwrap();
    assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);

    let wrong_token = reqwest::Client::new()
        .get(&diag_url)
        .bearer_auth("wrong-token")
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_token.status(), reqwest::StatusCode::UNAUTHORIZED);

    let authed = reqwest::Client::new()
        .get(&diag_url)
        .bearer_auth("secret")
        .send()
        .await
        .unwrap();
    assert_eq!(authed.status(), reqwest::StatusCode::OK);
    let http_diag: Value = authed.json().await.unwrap();
    assert_eq!(http_diag["hostPid"], mcp_diag_val["value"]["hostPid"]);
    assert!(http_diag["hostLog"]["ringLen"].as_u64().unwrap_or(0) >= 1);

    write(&mut ws, json!({"type": "unsubscribe", "subId": "u1"})).await;
    drop(ws);
    server.abort();
    host.shutdown().await;
}

fn test_fleet_machine(
    node_id: &str,
    name: &str,
    running: u32,
    attention: u32,
    cpu_percent: u32,
) -> goat2_contracts::FleetMachine {
    goat2_contracts::FleetMachine {
        status: goat2_contracts::MachineStatus {
            machine: MachineRef {
                node_id: node_id.into(),
                name: name.into(),
            },
            state: goat2_contracts::MachineState::Online,
            path: Some(goat2_contracts::MachinePath::Direct),
            direct_route: None,
            last_seen_at: Some("2026-12-01T12:00:00Z".into()),
            version: Some("0.9.0".into()),
        },
        sample: Some(goat2_contracts::HostSample {
            cpu_percent,
            memory_used_bytes: 1024 * 1024 * (cpu_percent as u64 + 1),
            memory_total_bytes: 16 * 1024 * 1024 * 1024,
            load_per_core: Some(0.5),
            disk: goat2_contracts::HostDiskPressure {
                level: goat2_contracts::HostPressureLevel::Ok,
                since: "2026-12-01T12:00:00Z".into(),
                available_bytes: 100_000_000_000,
                total_bytes: 200_000_000_000,
            },
            max_threads: Some(16),
            heavy_slots: 2,
            pressure: goat2_contracts::HostPressure {
                level: goat2_contracts::HostPressureLevel::Ok,
                since: "2026-12-01T12:00:00Z".into(),
                reasons: Vec::new(),
                load_per_core: Some(0.5),
                event_loop_delay_ms: Some(1),
            },
            admission: goat2_contracts::HostAdmission {
                running,
                waiting: attention,
                waiting_thread_ids: Vec::new(),
                max_runs: None,
            },
        }),
        cached: None,
        work: Some(goat2_contracts::FleetMachineWork {
            running,
            attention,
            agents: if running > 0 {
                vec![goat2_contracts::FleetAgentWork {
                    instance_id: "codex".into(),
                    running,
                    attention,
                }]
            } else {
                Vec::new()
            },
        }),
    }
}

#[test]
fn project_fleet_summary_falls_back_to_sample_admission_and_omits_unknown_counts() {
    let mut m_b = test_fleet_machine("node-b", "Node B", 3, 2, 20);
    m_b.work = None; // exercises admission fallback (running + waiting)
    let mut m_c = test_fleet_machine("node-c", "Node C", 0, 0, 0);
    m_c.work = None;
    m_c.sample = None; // unknown counts stay None, never fabricated 0
    let m_a = test_fleet_machine("node-a", "Node A", 2, 1, 10);
    let snap = goat2_contracts::FleetSnapshot {
        machines: vec![m_c, m_b, m_a],
        alerts: Vec::new(),
    };
    let (summaries, alerts) = super::project_fleet_summary(&snap);
    assert_eq!(alerts, 0);
    assert_eq!(summaries.len(), 3);
    assert_eq!(summaries[0].machine.node_id, "node-a");
    assert_eq!(summaries[0].running, Some(2));
    assert_eq!(summaries[0].waiting, Some(1));
    assert_eq!(summaries[0].threads, Some(3));
    assert_eq!(summaries[0].agents, Some(1));
    assert_eq!(summaries[1].machine.node_id, "node-b");
    assert_eq!(summaries[1].running, Some(3));
    assert_eq!(summaries[1].waiting, Some(2));
    assert_eq!(summaries[1].threads, Some(5));
    assert_eq!(summaries[1].agents, None);
    assert_eq!(summaries[2].machine.node_id, "node-c");
    assert_eq!(summaries[2].running, None);
    assert_eq!(summaries[2].waiting, None);
    assert_eq!(summaries[2].threads, None);
    assert_eq!(summaries[2].agents, None);
}

#[tokio::test]
async fn subscribe_fleet_summary_30_machines_delta_removal_and_zero_churn_on_telemetry() {
    let (_dir, host, url) = setup().await;
    // Seed 30 machines in reverse order to verify deterministic sorting by node_id.
    let mut machines: Vec<goat2_contracts::FleetMachine> = (0..30u32)
        .rev()
        .map(|i| {
            test_fleet_machine(
                &format!("node-{i:02}"),
                &format!("Machine {i:02}"),
                i % 3,
                0,
                15,
            )
        })
        .collect();
    *host.fleet_snapshot.lock().unwrap() = Some(Ok(goat2_contracts::FleetSnapshot {
        machines: machines.clone(),
        alerts: Vec::new(),
    }));
    host.host_status_tick.send_modify(|n| *n += 1);

    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type": "subscribe_fleet_summary", "subId": "fs-30"}),
    )
    .await;

    // 1. Initial FleetSummary has all 30 machines sorted by node_id and seq == 1.
    let first = read_until(&mut ws, |f| {
        f["type"] == "fleet_summary" && f["subId"] == "fs-30"
    })
    .await;
    assert_eq!(first["seq"], 1, "{first}");
    assert_eq!(first["alertCount"], 0, "{first}");
    let arr = first["machines"].as_array().unwrap();
    assert_eq!(arr.len(), 30);
    assert_eq!(arr[0]["machine"]["nodeId"], "node-00");
    assert_eq!(arr[29]["machine"]["nodeId"], "node-29");
    let parsed: HostFrame = serde_json::from_value(first).expect("valid HostFrame::FleetSummary");
    assert!(matches!(parsed, HostFrame::FleetSummary { seq: 1, .. }));

    // 2. Telemetry-only and lastSeenAt-only ticks on all 30 machines -> 0 delta frames!
    for m in &mut machines {
        m.status.last_seen_at = Some("2026-12-01T12:00:15Z".into());
        if let Some(s) = m.sample.as_mut() {
            s.cpu_percent = 88;
            s.memory_used_bytes += 4096;
        }
    }
    *host.fleet_snapshot.lock().unwrap() = Some(Ok(goat2_contracts::FleetSnapshot {
        machines: machines.clone(),
        alerts: Vec::new(),
    }));
    host.host_status_tick.send_modify(|n| *n += 1);

    // Send a ping-like marker? Use an unsubscribe of a non-existent id or a command to flush,
    // or assert no frame arrives before the next real delta (and verify seq == 2 on next delta!).
    tokio::time::sleep(Duration::from_millis(50)).await;

    // 3. Mutate 1 machine (node-12) -> FleetDelta with seq == 2 and ONLY 1 updated entry (not 30!).
    let target = machines
        .iter_mut()
        .find(|m| m.status.machine.node_id == "node-12")
        .unwrap();
    target.work.as_mut().unwrap().running = 7;
    target.work.as_mut().unwrap().attention = 2;
    *host.fleet_snapshot.lock().unwrap() = Some(Ok(goat2_contracts::FleetSnapshot {
        machines: machines.clone(),
        alerts: Vec::new(),
    }));
    host.host_status_tick.send_modify(|n| *n += 1);

    let delta1 = read_until(&mut ws, |f| {
        f["type"] == "fleet_delta" && f["subId"] == "fs-30"
    })
    .await;
    assert_eq!(
        delta1["seq"], 2,
        "telemetry-only tick must NOT have bumped seq or emitted a frame: {delta1}"
    );
    let updated = delta1["updated"].as_array().unwrap();
    assert_eq!(
        updated.len(),
        1,
        "only 1 changed machine in delta: {delta1}"
    );
    assert_eq!(updated[0]["machine"]["nodeId"], "node-12");
    assert_eq!(updated[0]["running"], 7);
    assert_eq!(updated[0]["waiting"], 2);
    assert_eq!(updated[0]["threads"], 9);
    assert!(delta1.get("removed").is_none());
    assert!(delta1.get("alertCount").is_none());

    // 4. Remove 1 machine (node-05) and add 1 alert -> FleetDelta with seq == 3.
    machines.retain(|m| m.status.machine.node_id != "node-05");
    let alert = goat2_contracts::FleetAlert {
        kind: goat2_contracts::FleetAlertKind::Identity,
        tone: goat2_contracts::FleetAlertTone::Warning,
        machine: MachineRef {
            node_id: "aaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            name: "Unknown machine".into(),
        },
        key: "aaaaaaaaaaaaaaaaaaaaaaaaaa:identity".into(),
        label: "Unknown machine".into(),
        detail: "Refused".into(),
        action: None,
        lines: None,
        holder: None,
    };
    *host.fleet_snapshot.lock().unwrap() = Some(Ok(goat2_contracts::FleetSnapshot {
        machines: machines.clone(),
        alerts: vec![alert],
    }));
    host.host_status_tick.send_modify(|n| *n += 1);

    let delta2 = read_until(&mut ws, |f| {
        f["type"] == "fleet_delta" && f["subId"] == "fs-30" && f["seq"] == 3
    })
    .await;
    assert!(delta2.get("updated").is_none(), "{delta2}");
    assert_eq!(delta2["removed"], json!(["node-05"]));
    assert_eq!(delta2["alertCount"], 1);
    let parsed_delta: HostFrame =
        serde_json::from_value(delta2).expect("valid HostFrame::FleetDelta");
    assert!(matches!(parsed_delta, HostFrame::FleetDelta { seq: 3, .. }));
}
