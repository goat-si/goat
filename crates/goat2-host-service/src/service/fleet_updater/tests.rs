use super::*;
use std::sync::atomic::Ordering;

use super::test_support::*;

/// GOAT 1 #3262 (P0-01.5): a failed command's output is redacted and bounded before it
/// becomes an error, which apply results carry to the UI and `tracing::warn!` writes to the
/// host log.
#[test]
fn failure_detail_is_redacted_and_bounded() {
    let token = "ghp_0123456789abcdefghijklmnopqrstuvwxyzAB";
    let output = format!(
        "npm ERR! code E401\nfatal: Authorization: Bearer {token}\n{}\nnpm ERR! end\n",
        "x".repeat(100_000)
    );
    let detail = failure_detail(&output);
    assert!(!detail.contains(token), "command output kept a token");
    assert!(
        detail.len() <= crate::ssh::host_prepare::MAX_COMMAND_OUTPUT_DETAIL_BYTES,
        "command output kept unbounded: {} bytes",
        detail.len()
    );
    assert!(detail.starts_with("npm ERR! code E401"), "keeps the start");
    assert!(detail.ends_with("npm ERR! end"), "keeps the end");
    assert_eq!(failure_detail("  \n "), "");
    assert_eq!(failure_detail(" plain error \n"), "plain error");
}

/// Review R1 P1: versions a successful probe keeps are redacted and bounded.
#[test]
fn probed_runtime_versions_are_checked() {
    let token = "ghp_0123456789abcdefghijklmnopqrstuvwxyzAB";
    let long = "z".repeat(10_000);
    // #4769: text without a version is no version at all; a version found is bounded.
    assert_eq!(
        extract_version_token(&format!("Authorization: Bearer {token} {long}")),
        None
    );
    let kept = extract_version_token(&format!("{{\"version\":\"{long}\"}}")).unwrap();
    assert!(kept.len() <= MAX_VERSION_TEXT_BYTES, "{} bytes", kept.len());
    assert_eq!(
        extract_version_token("2.1.3 (Claude Code)").as_deref(),
        Some("2.1.3")
    );
    assert!(
        !extract_version_token(&format!("{{\"version\":\"Bearer {token}\"}}"))
            .expect("version")
            .contains(token)
    );
}

/// #4769: a version is a version token on any line; warnings and error text are never versions.
#[test]
fn version_text_is_a_token_from_any_line_and_never_other_text() {
    assert_eq!(
        extract_version_token(
            "(node:4242) ExperimentalWarning: SQLite is an experimental feature\n0.174.0\n"
        )
        .as_deref(),
        Some("0.174.0")
    );
    assert_eq!(
        extract_version_token("codex-cli v0.174.0").as_deref(),
        Some("0.174.0")
    );
    assert_eq!(
        extract_version_token("(node:4242) DeprecationWarning: punycode is deprecated"),
        None
    );
    assert_eq!(extract_version_token("sh: 1: codex: not found"), None);
    assert_eq!(extract_version_token(""), None);
}

#[tokio::test]
async fn unavailable_remote_server_suppresses_runtimes() {
    let target = mk_target("remote", "remote", "remote", false, &[]);
    let backend = MockFleetBackend::new(vec![MockTargetBehavior {
        target: target.clone(),
        servers: Err("GOAT server unavailable".into()),
        runtimes: Ok(vec![mk_cli("codex", "1.0.0", "2.0.0")]),
        probe_delay: None,
        hang_probe: false,
    }]);
    let TargetProbeOutcome::Completed {
        servers,
        runtimes,
        errors,
        ..
    } = probe_single_target(&backend, &target, true).await
    else {
        panic!("probe incomplete")
    };
    assert!(servers.is_empty());
    assert!(runtimes.is_empty());
    assert!(
        errors
            .iter()
            .any(|e| e.error.contains("GOAT server unavailable"))
    );
}

#[test]
fn answering_host_status_requires_true_running_field() {
    assert_eq!(
        parse_answering_host_status(r#"{"running":true,"version":"1.2.3"}"#),
        Ok(Some("1.2.3".into()))
    );
    assert_eq!(parse_answering_host_status(r#"{"running":true}"#), Ok(None));
    for raw in [
        r#"{"running":false}"#,
        r#"{}"#,
        r#"{"running":"true"}"#,
        "not json",
    ] {
        assert!(parse_answering_host_status(raw).is_err(), "{raw}");
    }
}

fn mk_opencodex(
    role: Option<OpenCodexRole>,
    current: &str,
    available: &str,
) -> RuntimeProbeSnapshot {
    RuntimeProbeSnapshot {
        runtime: OPENCODEX_RUNTIME.to_string(),
        kind: FleetRuntimeKind::Opencodex,
        open_codex_role: role,
        current_version: Some(current.to_string()),
        available_version: Some(available.to_string()),
        selectable: true,
        reason: None,
        migrate_from: None,
    }
}

#[tokio::test]
async fn fleet_check_scans_local_and_remotes_in_parallel_with_bounded_concurrency() {
    let behaviors = vec![
        MockTargetBehavior {
            target: mk_target("local", "local", "This Machine", true, &["localhost"]),
            servers: Ok(vec![
                mk_server(FleetServerKind::DesktopApp, "1.0.0", "1.1.0"),
                mk_server(FleetServerKind::HostServer, "1.0.0", "1.1.0"),
            ]),
            runtimes: Ok(vec![
                mk_cli("codex", "0.5.0", "0.6.0"),
                mk_opencodex(Some(OpenCodexRole::Home), "0.9.0", "0.10.0"),
            ]),
            probe_delay: Some(Duration::from_millis(25)),
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("alpha", "alpha", "Alpha", false, &[]),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "1.0.0",
                "1.1.0",
            )]),
            runtimes: Ok(vec![
                mk_cli("claude", "2.0.0", "2.1.0"),
                mk_opencodex(Some(OpenCodexRole::Child), "0.9.0", "0.10.0"),
            ]),
            probe_delay: Some(Duration::from_millis(25)),
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("beta", "beta", "Beta", false, &[]),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "1.1.0",
                "1.1.0",
            )]),
            runtimes: Ok(vec![mk_cli("agy", "1.0.0", "1.2.0")]),
            probe_delay: Some(Duration::from_millis(25)),
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("gamma", "gamma", "Gamma", false, &[]),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "1.0.0",
                "1.1.0",
            )]),
            runtimes: Ok(vec![mk_cli("cursor", "0.1.0", "0.2.0")]),
            probe_delay: Some(Duration::from_millis(25)),
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("delta", "delta", "Delta", false, &[]),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "1.0.0",
                "1.1.0",
            )]),
            runtimes: Ok(vec![mk_cli("opencode", "0.3.0", "0.4.0")]),
            probe_delay: Some(Duration::from_millis(25)),
            hang_probe: false,
        },
    ];

    let backend = Arc::new(MockFleetBackend::new(behaviors));
    let updater = FleetUpdater::with_config(
        Arc::clone(&backend) as Arc<dyn FleetBackend>,
        FleetUpdaterConfig {
            max_concurrency: 2,
            per_host_timeout: Duration::from_secs(5),
            check_soft_budget: Duration::from_secs(5),
            ..FleetUpdaterConfig::default()
        },
    );

    let result = updater.check(true, None).await;

    assert!(!result.checking_more);
    assert!(result.timed_out_hosts.is_empty());
    assert!(result.errors.is_empty());

    let peak = backend.peak_probes.load(Ordering::SeqCst);
    assert!(
        peak <= 2,
        "expected peak concurrent probes <= 2, observed {peak}"
    );
    assert!(peak >= 1);

    // Local entries must appear first (DesktopApp then HostServer), followed by remotes alphabetically.
    let server_ids: Vec<&str> = result
        .app_and_servers
        .iter()
        .map(|e| e.id.as_str())
        .collect();
    assert_eq!(
        server_ids,
        vec![
            "local:desktop",
            "local:server",
            "alpha:server",
            "beta:server",
            "delta:server",
            "gamma:server",
        ]
    );
    assert!(result.app_and_servers[0].is_local);
    assert_eq!(result.app_and_servers[0].kind, FleetServerKind::DesktopApp);
    assert!(result.app_and_servers[1].is_local);
    assert_eq!(result.app_and_servers[1].kind, FleetServerKind::HostServer);
    // Beta is already at 1.1.0 -> update_available == false.
    let beta = result
        .app_and_servers
        .iter()
        .find(|e| e.id == "beta:server")
        .unwrap();
    assert!(!beta.update_available);

    // Verify provider CLIs and OpenCodex roles are present.
    let local_ocx = result
        .runtimes
        .iter()
        .find(|r| r.id == "local:opencodex")
        .unwrap();
    assert_eq!(local_ocx.kind, FleetRuntimeKind::Opencodex);
    assert_eq!(local_ocx.open_codex_role, Some(OpenCodexRole::Home));

    let alpha_ocx = result
        .runtimes
        .iter()
        .find(|r| r.id == "alpha:opencodex")
        .unwrap();
    assert_eq!(alpha_ocx.kind, FleetRuntimeKind::Opencodex);
    assert_eq!(alpha_ocx.open_codex_role, Some(OpenCodexRole::Child));

    assert!(result.runtimes.iter().any(|r| {
        r.id == "local:codex" && r.kind == FleetRuntimeKind::ProviderCli && r.update_available
    }));
}

#[tokio::test]
async fn concurrent_checks_share_discovery_and_probe() {
    let mut backend = MockFleetBackend::new(vec![MockTargetBehavior {
        target: mk_target("one", "one", "One", false, &[]),
        servers: Ok(vec![]),
        runtimes: Ok(vec![]),
        probe_delay: None,
        hang_probe: false,
    }]);
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    backend.discovery_pause = Some((entered.clone(), release.clone()));
    let backend = Arc::new(backend);
    let updater = Arc::new(FleetUpdater::new(backend.clone()));
    let first_updater = updater.clone();
    let first = tokio::spawn(async move { first_updater.check(false, None).await });
    tokio::time::timeout(Duration::from_secs(10), entered.notified())
        .await
        .unwrap();
    let mut second = Box::pin(updater.check(false, None));
    assert!(futures_util::poll!(second.as_mut()).is_pending());
    assert_eq!(backend.discovery_count.load(Ordering::SeqCst), 1);
    release.notify_one();
    tokio::time::timeout(Duration::from_secs(10), first)
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), second)
        .await
        .unwrap();
    assert_eq!(backend.discovery_count.load(Ordering::SeqCst), 1);
    assert_eq!(backend.probe_count("one"), 1);
}

#[tokio::test]
async fn slow_fleet_probe_survives_repeated_checks() {
    tokio::time::pause();
    let backend = Arc::new(MockFleetBackend::new(vec![MockTargetBehavior {
        target: mk_target("slow-box", "slow-box", "Slow Box", false, &[]),
        servers: Ok(vec![mk_server(
            FleetServerKind::HostServer,
            "1.0.0",
            "1.1.0",
        )]),
        runtimes: Ok(vec![]),
        probe_delay: Some(Duration::from_secs(20)),
        hang_probe: false,
    }]));
    let updater = FleetUpdater::with_config(
        backend.clone(),
        FleetUpdaterConfig {
            per_host_timeout: Duration::from_secs(30),
            check_soft_budget: Duration::from_secs(5),
            ..FleetUpdaterConfig::default()
        },
    );
    assert!(updater.check(false, None).await.checking_more);
    assert!(updater.check(false, None).await.checking_more);
    tokio::time::advance(Duration::from_secs(10)).await;
    let result = updater.check(false, None).await;
    assert!(!result.checking_more);
    assert!(
        result
            .app_and_servers
            .iter()
            .any(|row| row.host == "slow-box")
    );
    assert_eq!(backend.probe_count("slow-box"), 1);
}

#[tokio::test]
async fn long_queued_scan_keeps_earlier_results_across_polls() {
    tokio::time::pause();
    let behaviors = ["a", "b", "c"]
        .into_iter()
        .map(|host| MockTargetBehavior {
            target: mk_target(host, host, host, false, &[]),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "1.0.0",
                "1.1.0",
            )]),
            runtimes: Ok(vec![]),
            probe_delay: Some(Duration::from_secs(40)),
            hang_probe: false,
        })
        .collect();
    let backend = Arc::new(MockFleetBackend::new(behaviors));
    let updater = FleetUpdater::with_config(
        backend.clone(),
        FleetUpdaterConfig {
            max_concurrency: 1,
            per_host_timeout: Duration::from_secs(60),
            check_soft_budget: Duration::from_secs(5),
            ..FleetUpdaterConfig::default()
        },
    );
    let mut final_result = None;
    for _ in 0..30 {
        let result = updater.check(false, None).await;
        if !result.checking_more {
            final_result = Some(result);
            break;
        }
    }
    assert_eq!(
        final_result
            .expect("all queued probes must complete")
            .app_and_servers
            .len(),
        3
    );
    for host in ["a", "b", "c"] {
        assert_eq!(backend.probe_count(host), 1);
    }
}

#[tokio::test]
async fn timed_out_probe_is_terminal_until_targeted_retry() {
    tokio::time::pause();
    let backend = Arc::new(MockFleetBackend::new(vec![MockTargetBehavior {
        target: mk_target("slow-box", "slow-box", "Slow Box", false, &[]),
        servers: Ok(vec![]),
        runtimes: Ok(vec![]),
        probe_delay: None,
        hang_probe: true,
    }]));
    let updater = FleetUpdater::with_config(
        backend.clone(),
        FleetUpdaterConfig {
            per_host_timeout: Duration::from_secs(30),
            check_soft_budget: Duration::from_secs(5),
            ..FleetUpdaterConfig::default()
        },
    );
    assert!(updater.check(false, None).await.checking_more);
    tokio::time::advance(Duration::from_secs(25)).await;
    let result = updater.check(false, None).await;
    assert!(!result.checking_more);
    assert_eq!(result.timed_out_hosts, vec!["slow-box"]);
    assert_eq!(result.errors[0].error, "Slow Box did not answer in 30 s");
    assert!(!updater.check(false, None).await.checking_more);
    assert_eq!(backend.probe_count("slow-box"), 1);
    assert!(
        updater
            .check_with_force(false, Some(vec!["slow-box".into()]), true)
            .await
            .checking_more
    );
    assert_eq!(backend.probe_count("slow-box"), 2);
}

#[tokio::test]
async fn targeted_refresh_preserves_other_targets_for_apply() {
    let behaviors = ["local", "remote"]
        .into_iter()
        .map(|host| MockTargetBehavior {
            target: mk_target(host, host, host, host == "local", &[]),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "1.0.0",
                "1.1.0",
            )]),
            runtimes: Ok(vec![]),
            probe_delay: None,
            hang_probe: false,
        })
        .collect();
    let backend = Arc::new(MockFleetBackend::new(behaviors));
    let updater = FleetUpdater::new(backend.clone());
    assert_eq!(updater.check(false, None).await.app_and_servers.len(), 2);
    assert_eq!(
        updater
            .check_with_force(false, Some(vec!["remote".into()]), true)
            .await
            .app_and_servers
            .len(),
        1
    );
    assert_eq!(updater.last_check().unwrap().app_and_servers.len(), 2);
    assert_eq!(backend.probe_count("local"), 1);
    assert_eq!(backend.probe_count("remote"), 2);
}

#[tokio::test]
async fn fleet_check_partial_progress_on_slow_host_sets_checking_more() {
    let behaviors = vec![
        MockTargetBehavior {
            target: mk_target("local", "local", "Local", true, &[]),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "1.0.0",
                "1.1.0",
            )]),
            runtimes: Ok(vec![mk_cli("codex", "0.5.0", "0.6.0")]),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("slow-box", "slow-box", "Slow Box", false, &[]),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "1.0.0",
                "1.1.0",
            )]),
            runtimes: Ok(vec![]),
            probe_delay: None,
            hang_probe: true,
        },
    ];

    // Case 1: per-host timeout triggers before soft budget.
    let backend = Arc::new(MockFleetBackend::new(behaviors.clone()));
    let updater = FleetUpdater::with_config(
        Arc::clone(&backend) as Arc<dyn FleetBackend>,
        FleetUpdaterConfig {
            max_concurrency: 4,
            per_host_timeout: Duration::from_millis(60),
            check_soft_budget: Duration::from_secs(5),
            ..FleetUpdaterConfig::default()
        },
    );

    let result = updater.check(true, None).await;
    assert!(!result.checking_more);
    assert_eq!(result.timed_out_hosts, vec!["slow-box"]);
    assert_eq!(result.errors[0].error, "Slow Box did not answer in 0.06 s");
    assert!(
        result
            .app_and_servers
            .iter()
            .any(|s| s.id == "local:server")
    );
    assert!(result.runtimes.iter().any(|r| r.id == "local:codex"));

    // Case 2: overall check_soft_budget fires before per_host_timeout.
    let backend_budget = Arc::new(MockFleetBackend::new(behaviors));
    let updater_budget = FleetUpdater::with_config(
        Arc::clone(&backend_budget) as Arc<dyn FleetBackend>,
        FleetUpdaterConfig {
            max_concurrency: 4,
            per_host_timeout: Duration::from_secs(10),
            check_soft_budget: Duration::from_millis(60),
            ..FleetUpdaterConfig::default()
        },
    );
    let budget_result = updater_budget.check(true, None).await;
    assert!(budget_result.checking_more);
    assert!(budget_result.timed_out_hosts.is_empty());
    assert!(
        budget_result
            .app_and_servers
            .iter()
            .any(|s| s.id == "local:server")
    );
}

#[tokio::test]
async fn fleet_check_deduplicates_aliases_across_pen_and_ssh() {
    let behaviors = vec![
        MockTargetBehavior {
            target: mk_target("local", "local", "Local", true, &["localhost"]),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "1.0.0",
                "1.1.0",
            )]),
            runtimes: Ok(vec![]),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target(
                "pen-mac-studio",
                "pen-mac-studio",
                "Mac Studio",
                false,
                &["mac-studio", "mac-studio.ts.net"],
            ),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "1.0.0",
                "1.1.0",
            )]),
            runtimes: Ok(vec![]),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target(
                "mac-studio",
                "mac-studio",
                "mac-studio",
                false,
                &["MAC-STUDIO."],
            ),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "1.0.0",
                "1.1.0",
            )]),
            runtimes: Ok(vec![]),
            probe_delay: None,
            hang_probe: false,
        },
    ];

    let backend = Arc::new(MockFleetBackend::new(behaviors));
    let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
    let result = updater.check(false, None).await;

    assert_eq!(result.app_and_servers.len(), 2);
    assert_eq!(backend.probe_count("local"), 1);
    assert_eq!(
        backend.probe_count("pen-mac-studio") + backend.probe_count("mac-studio"),
        1,
        "Pen and SSH aliases for the same machine must be probed exactly once"
    );
}

#[tokio::test]
async fn fleet_apply_enforces_opencodex_home_before_children_even_when_reversed() {
    let behaviors = vec![
        MockTargetBehavior {
            target: mk_target("home-box", "home-box", "Home Box", true, &[]),
            servers: Ok(vec![]),
            runtimes: Ok(vec![mk_opencodex(
                Some(OpenCodexRole::Home),
                "0.9.0",
                "0.10.0",
            )]),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("child-a", "child-a", "Child A", false, &[]),
            servers: Ok(vec![]),
            runtimes: Ok(vec![mk_opencodex(
                Some(OpenCodexRole::Child),
                "0.9.0",
                "0.10.0",
            )]),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("child-b", "child-b", "Child B", false, &[]),
            servers: Ok(vec![]),
            runtimes: Ok(vec![mk_opencodex(
                Some(OpenCodexRole::Child),
                "0.9.0",
                "0.10.0",
            )]),
            probe_delay: None,
            hang_probe: false,
        },
    ];

    let backend = Arc::new(MockFleetBackend::new(behaviors));
    // Add a delay to Home so any premature concurrent Child start would interleave in the trace.
    backend.set_runtime_delay("home-box:opencodex", Duration::from_millis(30));

    let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);

    // Pass children BEFORE home to verify strict reordering.
    let result = updater
        .apply(
            vec![],
            vec![
                "child-b:opencodex".to_string(),
                "child-a:opencodex".to_string(),
                "home-box:opencodex".to_string(),
            ],
        )
        .await;

    assert!(result.open_codex_order_enforced);
    assert_eq!(result.succeeded, 3);
    assert_eq!(result.failed, 0);
    assert_eq!(result.skipped, 0);

    let trace = backend.trace();
    assert_eq!(trace.len(), 6);
    assert_eq!(trace[0], "start:home-box:opencodex");
    assert_eq!(trace[1], "finish:home-box:opencodex");
    let child_events = &trace[2..];
    assert!(child_events.contains(&"start:child-a:opencodex".to_string()));
    assert!(child_events.contains(&"finish:child-a:opencodex".to_string()));
    assert!(child_events.contains(&"start:child-b:opencodex".to_string()));
    assert!(child_events.contains(&"finish:child-b:opencodex".to_string()));
}

#[tokio::test]
async fn fleet_apply_home_failure_fail_closed_skips_all_children() {
    let behaviors = vec![
        MockTargetBehavior {
            target: mk_target("home-box", "home-box", "Home Box", true, &[]),
            servers: Ok(vec![]),
            runtimes: Ok(vec![mk_opencodex(
                Some(OpenCodexRole::Home),
                "0.9.0",
                "0.10.0",
            )]),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("child-a", "child-a", "Child A", false, &[]),
            servers: Ok(vec![]),
            runtimes: Ok(vec![mk_opencodex(
                Some(OpenCodexRole::Child),
                "0.9.0",
                "0.10.0",
            )]),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("child-b", "child-b", "Child B", false, &[]),
            servers: Ok(vec![]),
            runtimes: Ok(vec![mk_opencodex(
                Some(OpenCodexRole::Child),
                "0.9.0",
                "0.10.0",
            )]),
            probe_delay: None,
            hang_probe: false,
        },
    ];

    let backend = Arc::new(MockFleetBackend::new(behaviors));
    backend.set_runtime_outcome(
        "home-box:opencodex",
        Err("checksum mismatch on home binary".to_string()),
    );

    let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
    let result = updater
        .apply(
            vec![],
            vec![
                "child-b:opencodex".to_string(),
                "home-box:opencodex".to_string(),
                "child-a:opencodex".to_string(),
            ],
        )
        .await;

    assert!(result.open_codex_order_enforced);
    assert_eq!(result.failed, 1);
    assert_eq!(result.skipped, 2);
    assert_eq!(result.succeeded, 0);

    // Zero Child apply calls may have been executed.
    let trace = backend.trace();
    assert_eq!(
        trace,
        vec!["start:home-box:opencodex", "finish:home-box:opencodex"]
    );

    let home_item = result
        .runtimes
        .iter()
        .find(|r| r.id == "home-box:opencodex")
        .unwrap();
    assert_eq!(home_item.status, FleetApplyItemStatus::Failed);
    assert_eq!(home_item.open_codex_role, Some(OpenCodexRole::Home));

    for child_id in ["child-a:opencodex", "child-b:opencodex"] {
        let item = result.runtimes.iter().find(|r| r.id == child_id).unwrap();
        assert_eq!(item.status, FleetApplyItemStatus::Skipped);
        assert_eq!(item.open_codex_role, Some(OpenCodexRole::Child));
        let err = item.error.as_deref().unwrap_or("");
        assert!(
            err.contains("Home failed") && err.contains("checksum mismatch"),
            "expected skip reason referencing Home failure, got: {err}"
        );
    }
}

#[tokio::test]
async fn fleet_apply_updates_servers_and_provider_clis_in_place() {
    let behaviors = vec![
        MockTargetBehavior {
            target: mk_target("local", "local", "Local", true, &[]),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "1.0.0",
                "1.1.0",
            )]),
            runtimes: Ok(vec![mk_cli("codex", "0.5.0", "0.6.0")]),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("remote-1", "remote-1", "Remote 1", false, &[]),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "1.1.0",
                "1.1.0",
            )]),
            runtimes: Ok(vec![mk_cli("claude", "2.0.0", "2.1.0")]),
            probe_delay: None,
            hang_probe: false,
        },
    ];

    let backend = Arc::new(MockFleetBackend::new(behaviors));
    backend.set_server_outcome(
        "remote-1:server",
        Ok(ApplyStepOutcome {
            status: FleetApplyItemStatus::AlreadyCurrent,
            from_version: Some("1.1.0".to_string()),
            to_version: Some("1.1.0".to_string()),
        }),
    );

    let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
    // Deliberately test bare `<target.id>` ("remote-1") resolution AND unknown target handling.
    let result = updater
        .apply(
            vec![
                "local:server".to_string(),
                "remote-1".to_string(),
                "ghost:server".to_string(),
            ],
            vec!["local:codex".to_string(), "remote-1:claude".to_string()],
        )
        .await;

    assert!(result.open_codex_order_enforced);
    assert_eq!(result.servers.len(), 3);
    assert_eq!(result.servers[0].id, "local:server");
    assert_eq!(result.servers[0].status, FleetApplyItemStatus::Updated);
    assert_eq!(result.servers[0].to_version.as_deref(), Some("1.1.0"));

    assert_eq!(result.servers[1].id, "remote-1:server");
    assert_eq!(
        result.servers[1].status,
        FleetApplyItemStatus::AlreadyCurrent
    );

    assert_eq!(result.servers[2].id, "ghost:server");
    assert_eq!(result.servers[2].status, FleetApplyItemStatus::Failed);
    assert!(
        result.servers[2]
            .error
            .as_deref()
            .unwrap_or("")
            .contains("unknown update target")
    );

    assert_eq!(result.runtimes.len(), 2);
    assert_eq!(result.runtimes[0].id, "local:codex");
    assert_eq!(result.runtimes[0].status, FleetApplyItemStatus::Updated);
    assert_eq!(result.runtimes[1].id, "remote-1:claude");
    assert_eq!(result.runtimes[1].status, FleetApplyItemStatus::Updated);

    assert_eq!(result.succeeded, 4);
    assert_eq!(result.failed, 1);
    assert_eq!(result.skipped, 0);
}

use super::super::opencodex_child_sync::{ChildSyncAnswer, ChildSyncer};

const LINK_A: &str = "lnk_0000000000000a0a";
const LINK_B: &str = "lnk_0000000000000b0b";
/// The Home's `ocx link status --json` for child-a and child-b.
const CHILD_LINKS: &str = r#"{"links":[{"id":"lnk_0000000000000a0a","alias":"child-a","direction":"hub-initiated","state":"connected"},{"id":"lnk_0000000000000b0b","alias":"child-b","direction":"hub-initiated","state":"connected"}]}"#;

/// Stands in for the host's Pen side: answers per Child and records what it was asked.
struct PenSyncerFake {
    answers: HashMap<String, ChildSyncAnswer>,
    asked: Mutex<Vec<(String, String)>>,
}

impl PenSyncerFake {
    fn answering(answers: &[(&str, ChildSyncAnswer)]) -> Self {
        Self {
            answers: answers
                .iter()
                .map(|(h, a)| ((*h).to_owned(), a.clone()))
                .collect(),
            asked: Mutex::new(Vec::new()),
        }
    }
    fn asked(&self) -> Vec<(String, String)> {
        let mut asked = self.asked.lock().unwrap().clone();
        asked.sort();
        asked
    }
}

#[async_trait]
impl ChildSyncer for PenSyncerFake {
    async fn child_sync(
        &self,
        child: &FleetTarget,
        link_id: &str,
        _deadline: Duration,
    ) -> ChildSyncAnswer {
        self.asked
            .lock()
            .unwrap()
            .push((child.host.clone(), link_id.to_owned()));
        self.answers[&child.host].clone()
    }
}

/// The Child side: admission stays closed (the hold lives) while `ocx` runs, also past the deadline, when the
/// answer is unknown; the hold goes only when `ocx` ends.
#[tokio::test(start_paused = true)]
async fn a_bound_child_sync_holds_new_work_until_ocx_ends() {
    let backend = Arc::new(MockFleetBackend::new(Vec::new()));
    let (end, done) = tokio::sync::oneshot::channel();
    *backend.bound_sync.lock().unwrap() = Some(done);
    let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
    let hold = Arc::new(());
    let outcome = updater
        .run_bound_child_sync(LINK_A, Box::new(Arc::clone(&hold)))
        .await;
    assert_eq!(
        outcome,
        OpenCodexChildSyncOutcome::Unknown {
            cause: goat2_contracts::OpenCodexSyncUnknownCauseKnown::TimedOut.into()
        }
    );
    assert_eq!(backend.trace(), vec![format!("bound-sync:{LINK_A}")]);
    assert_eq!(
        Arc::strong_count(&hold),
        2,
        "ocx still runs: new work stays held"
    );
    end.send(Ok(BoundSyncEnd {
        code: Some(0),
        stdout: String::new(),
        stderr: String::new(),
        failure: String::new(),
    }))
    .unwrap();
    for _ in 0..100 {
        if Arc::strong_count(&hold) == 1 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(Arc::strong_count(&hold), 1, "ocx ended: the hold is gone");

    // Refused by the link check: typed, and the hold goes with the answer.
    let (end, done) = tokio::sync::oneshot::channel();
    *backend.bound_sync.lock().unwrap() = Some(done);
    end.send(Ok(BoundSyncEnd {
        code: Some(5),
        stdout: String::new(),
        stderr: "{\"phase\":\"child_link_mismatch\",\"reason\":\"disconnected\"}\n".to_owned(),
        failure: "exited with code 5".to_owned(),
    }))
    .unwrap();
    let hold = Arc::new(());
    let outcome = updater
        .run_bound_child_sync(LINK_A, Box::new(Arc::clone(&hold)))
        .await;
    assert!(
        matches!(outcome, OpenCodexChildSyncOutcome::LinkMismatch { ref reason } if reason.as_str() == "disconnected"),
        "{outcome:?}"
    );
    assert_eq!(Arc::strong_count(&hold), 1);

    // A malformed link id runs nothing.
    let outcome = updater.run_bound_child_sync("lnk_x", Box::new(())).await;
    assert!(matches!(outcome, OpenCodexChildSyncOutcome::Failed { .. }));
    assert_eq!(backend.trace().len(), 2);
}

/// Review r1: one fenced sync at a time on a Child (a second Home request is busy, nothing runs), and a hung ocx
/// does not hold the machine's work past the ceiling.
#[tokio::test(start_paused = true)]
async fn a_child_runs_one_bound_sync_at_a_time_and_a_hung_one_releases_the_hold() {
    let backend = Arc::new(MockFleetBackend::new(Vec::new()));
    let (end, done) = tokio::sync::oneshot::channel();
    *backend.bound_sync.lock().unwrap() = Some(done);
    let updater = Arc::new(FleetUpdater::new(
        Arc::clone(&backend) as Arc<dyn FleetBackend>
    ));
    let hold = Arc::new(());
    let first = {
        let updater = Arc::clone(&updater);
        let hold = Arc::clone(&hold);
        tokio::spawn(async move { updater.run_bound_child_sync(LINK_A, Box::new(hold)).await })
    };
    for _ in 0..100 {
        if backend.trace().len() == 1 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(backend.trace().len(), 1);
    let second = updater.run_bound_child_sync(LINK_A, Box::new(())).await;
    assert!(
        matches!(&second, OpenCodexChildSyncOutcome::Deferred { reason, .. } if reason.as_str() == "busy"),
        "{second:?}"
    );
    assert_eq!(backend.trace().len(), 1, "the second request ran nothing");
    // ocx never ends: unknown at the deadline, and the hold goes at the ceiling.
    assert!(matches!(
        first.await.unwrap(),
        OpenCodexChildSyncOutcome::Unknown { .. }
    ));
    assert_eq!(Arc::strong_count(&hold), 2);
    tokio::time::sleep(super::super::opencodex_child_sync::HOLD_CEILING).await;
    for _ in 0..100 {
        if Arc::strong_count(&hold) == 1 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(
        Arc::strong_count(&hold),
        1,
        "past the ceiling new work is admitted again"
    );
    drop(end);
}

fn home_and_children() -> Vec<MockTargetBehavior> {
    let opencodex = |id: &str, label: &str, local: bool, role| MockTargetBehavior {
        target: mk_target(id, id, label, local, &[]),
        servers: Ok(vec![]),
        runtimes: Ok(vec![mk_opencodex(Some(role), "0.10.0", "0.10.0")]),
        probe_delay: None,
        hang_probe: false,
    };
    vec![
        opencodex("home-box", "Home Box", true, OpenCodexRole::Home),
        opencodex("child-a", "Child A", false, OpenCodexRole::Child),
        opencodex("child-b", "Child B", false, OpenCodexRole::Child),
    ]
}

#[tokio::test]
async fn opencodex_sync_syncs_home_then_children_and_reports_models_loaded() {
    let behaviors = vec![
        MockTargetBehavior {
            target: mk_target("home-box", "home-box", "Home Box", true, &[]),
            servers: Ok(vec![]),
            runtimes: Ok(vec![mk_opencodex(
                Some(OpenCodexRole::Home),
                "0.10.0",
                "0.10.0",
            )]),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("child-a", "child-a", "Child A", false, &[]),
            servers: Ok(vec![]),
            runtimes: Ok(vec![mk_opencodex(
                Some(OpenCodexRole::Child),
                "0.10.0",
                "0.10.0",
            )]),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("child-b", "child-b", "Child B", false, &[]),
            servers: Ok(vec![]),
            runtimes: Ok(vec![mk_opencodex(
                Some(OpenCodexRole::Child),
                "0.10.0",
                "0.10.0",
            )]),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("plain-box", "plain-box", "Plain Box", false, &[]),
            servers: Ok(vec![]),
            runtimes: Ok(vec![mk_cli("codex", "0.6.0", "0.6.0")]),
            probe_delay: None,
            hang_probe: false,
        },
    ];

    let backend = Arc::new(MockFleetBackend::new(behaviors));
    backend.set_sync_delay("home-box", Duration::from_millis(30));
    backend.set_sync_outcome("home-box", Ok(14));
    backend.set_sync_outcome("child-a", Ok(14));
    backend.set_sync_outcome("child-b", Ok(14));

    backend.set_home_links(CHILD_LINKS);
    let syncer = Arc::new(PenSyncerFake::answering(&[
        (
            "child-a",
            ChildSyncAnswer::Answered(OpenCodexChildSyncOutcome::Synced { models_loaded: 14 }),
        ),
        (
            "child-b",
            ChildSyncAnswer::Answered(OpenCodexChildSyncOutcome::Synced { models_loaded: 14 }),
        ),
    ]));
    let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
    updater.set_child_syncer(syncer.clone());
    let result = updater.opencodex_sync(None).await;

    assert_eq!(result.home_host.as_deref(), Some("home-box"));
    assert_eq!(result.synced_hosts, vec!["home-box", "child-a", "child-b"]);
    assert!(result.failed_hosts.is_empty());
    assert!(result.deferred_hosts.is_empty() && result.unknown_hosts.is_empty());
    assert_eq!(result.models_loaded, 14);

    // P1-03.1: the Home syncs itself first; each Child is asked over Pen for this Home's link to it, and no
    // `ocx sync` runs here on a Child's behalf.
    assert_eq!(
        backend.trace(),
        vec!["start:home-box:home", "finish:home-box:home"]
    );
    assert_eq!(
        syncer.asked(),
        vec![
            ("child-a".to_owned(), LINK_A.to_owned()),
            ("child-b".to_owned(), LINK_B.to_owned())
        ]
    );
}

/// P1-03.1 (GOAT 1 #3004): a Child's `ocx sync` restarts its OpenCodex runtime and ends the turns it relays. A host
/// that cannot reach its Children over Pen (nothing there can hold their work) never runs it for them: they are
/// deferred as not fenced. Before, the Home ran `ocx sync` on every Child over SSH.
#[tokio::test]
async fn opencodex_sync_never_runs_an_unfenced_child_sync() {
    let backend = Arc::new(MockFleetBackend::new(home_and_children()));
    backend.set_sync_outcome("home-box", Ok(14));
    backend.set_sync_outcome("child-a", Ok(14));
    backend.set_sync_outcome("child-b", Ok(14));
    backend.set_home_links(CHILD_LINKS);
    let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
    let result = updater.opencodex_sync(None).await;

    assert_eq!(result.synced_hosts, vec!["home-box"]);
    assert_eq!(
        backend.trace(),
        vec!["start:home-box:home", "finish:home-box:home"]
    );
    let deferred: Vec<_> = result
        .deferred_hosts
        .iter()
        .map(|d| (d.host.as_str(), d.reason.as_str()))
        .collect();
    assert_eq!(
        deferred,
        vec![("child-a", "not_fenced"), ("child-b", "not_fenced")]
    );
}

/// A busy Child, a Child on another link, and one whose answer never came each land in their own list; none is
/// reported as synced, and none is retried.
#[tokio::test]
async fn opencodex_sync_reports_busy_mismatched_and_unknown_children_apart() {
    let backend = Arc::new(MockFleetBackend::new(home_and_children()));
    backend.set_sync_outcome("home-box", Ok(14));
    backend.set_home_links(CHILD_LINKS);
    let syncer = Arc::new(PenSyncerFake::answering(&[
        (
            "child-a",
            ChildSyncAnswer::Answered(OpenCodexChildSyncOutcome::Deferred {
                reason: goat2_contracts::OpenCodexSyncDeferralKnown::Busy.into(),
                busy_threads: Some(3),
            }),
        ),
        (
            "child-b",
            ChildSyncAnswer::Answered(OpenCodexChildSyncOutcome::LinkMismatch {
                reason: goat2_contracts::OpenCodexLinkMismatchReasonKnown::OtherLink.into(),
            }),
        ),
    ]));
    let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
    updater.set_child_syncer(syncer.clone());
    let result = updater.opencodex_sync(None).await;
    assert_eq!(result.synced_hosts, vec!["home-box"]);
    assert_eq!(result.deferred_hosts.len(), 1);
    assert_eq!(result.deferred_hosts[0].host, "child-a");
    assert_eq!(result.deferred_hosts[0].busy_threads, Some(3));
    assert_eq!(result.failed_hosts.len(), 1);
    assert_eq!(
        result.failed_hosts[0]
            .link_mismatch
            .as_ref()
            .map(|m| m.as_str()),
        Some("other_link")
    );

    let syncer = Arc::new(PenSyncerFake::answering(&[
        (
            "child-a",
            ChildSyncAnswer::Lost(
                goat2_contracts::OpenCodexSyncUnknownCauseKnown::StreamLost.into(),
            ),
        ),
        (
            "child-b",
            ChildSyncAnswer::Answered(OpenCodexChildSyncOutcome::Synced { models_loaded: 9 }),
        ),
    ]));
    let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
    updater.set_child_syncer(syncer.clone());
    let result = updater.opencodex_sync(None).await;
    assert_eq!(result.synced_hosts, vec!["home-box", "child-b"]);
    assert_eq!(result.unknown_hosts.len(), 1);
    assert_eq!(result.unknown_hosts[0].host, "child-a");
    assert_eq!(result.unknown_hosts[0].cause.as_str(), "stream_lost");
    // Asked once each: an unknown outcome is never retried.
    assert_eq!(syncer.asked().len(), 2);
}

#[tokio::test]
async fn opencodex_sync_home_failure_fail_closed_skips_children() {
    let behaviors = vec![
        MockTargetBehavior {
            target: mk_target("home-box", "home-box", "Home Box", true, &[]),
            servers: Ok(vec![]),
            runtimes: Ok(vec![mk_opencodex(
                Some(OpenCodexRole::Home),
                "0.10.0",
                "0.10.0",
            )]),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("child-a", "child-a", "Child A", false, &[]),
            servers: Ok(vec![]),
            runtimes: Ok(vec![mk_opencodex(
                Some(OpenCodexRole::Child),
                "0.10.0",
                "0.10.0",
            )]),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("child-b", "child-b", "Child B", false, &[]),
            servers: Ok(vec![]),
            runtimes: Ok(vec![mk_opencodex(
                Some(OpenCodexRole::Child),
                "0.10.0",
                "0.10.0",
            )]),
            probe_delay: None,
            hang_probe: false,
        },
    ];

    let backend = Arc::new(MockFleetBackend::new(behaviors));
    backend.set_sync_outcome("home-box", Err("ocx daemon unreachable".to_string()));
    backend.set_sync_outcome("child-a", Ok(14));
    backend.set_sync_outcome("child-b", Ok(14));

    let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
    let result = updater.opencodex_sync(None).await;

    assert_eq!(result.home_host.as_deref(), Some("home-box"));
    assert!(result.synced_hosts.is_empty());
    assert_eq!(result.models_loaded, 0);
    assert_eq!(result.failed_hosts.len(), 3);

    // Zero Child sync calls may have run.
    let trace = backend.trace();
    assert_eq!(trace, vec!["start:home-box:home", "finish:home-box:home"]);

    assert_eq!(result.failed_hosts[0].host, "home-box");
    assert_eq!(result.failed_hosts[0].role, Some(OpenCodexRole::Home));
    for child_failure in &result.failed_hosts[1..] {
        assert_eq!(child_failure.role, Some(OpenCodexRole::Child));
        assert!(
            child_failure
                .error
                .contains("skipped because OpenCodex Home sync failed")
        );
    }
}

#[tokio::test]
async fn opencodex_sync_partial_child_failure_reports_failed_host() {
    let behaviors = vec![
        MockTargetBehavior {
            target: mk_target("home-box", "home-box", "Home Box", true, &[]),
            servers: Ok(vec![]),
            runtimes: Ok(vec![mk_opencodex(
                Some(OpenCodexRole::Home),
                "0.10.0",
                "0.10.0",
            )]),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("child-a", "child-a", "Child A", false, &[]),
            servers: Ok(vec![]),
            runtimes: Ok(vec![mk_opencodex(
                Some(OpenCodexRole::Child),
                "0.10.0",
                "0.10.0",
            )]),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("child-b", "child-b", "Child B", false, &[]),
            servers: Ok(vec![]),
            runtimes: Ok(vec![mk_opencodex(
                Some(OpenCodexRole::Child),
                "0.10.0",
                "0.10.0",
            )]),
            probe_delay: None,
            hang_probe: false,
        },
    ];

    let backend = Arc::new(MockFleetBackend::new(behaviors));
    backend.set_sync_outcome("home-box", Ok(10));
    backend.set_home_links(CHILD_LINKS);
    let syncer = Arc::new(PenSyncerFake::answering(&[
        (
            "child-a",
            ChildSyncAnswer::Unreachable("ssh connection reset".to_string()),
        ),
        (
            "child-b",
            ChildSyncAnswer::Answered(OpenCodexChildSyncOutcome::Synced { models_loaded: 10 }),
        ),
    ]));

    let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
    updater.set_child_syncer(syncer);
    let result = updater.opencodex_sync(None).await;

    assert_eq!(result.home_host.as_deref(), Some("home-box"));
    assert_eq!(result.synced_hosts, vec!["home-box", "child-b"]);
    assert_eq!(result.models_loaded, 10);
    assert_eq!(result.failed_hosts.len(), 1);
    assert_eq!(result.failed_hosts[0].host, "child-a");
    assert_eq!(result.failed_hosts[0].role, Some(OpenCodexRole::Child));
    assert!(
        result.failed_hosts[0]
            .error
            .contains("ssh connection reset")
    );
}

#[tokio::test]
async fn fleet_apply_refuses_unknown_version_or_unselectable_instead_of_faking_already_current() {
    let backend = Arc::new(MockFleetBackend::new(vec![MockTargetBehavior {
        target: mk_target("local", "local", "Home", true, &["local"]),
        servers: Ok(vec![ServerProbeSnapshot {
            kind: FleetServerKind::HostServer,
            platform: "linux-x64".into(),
            current_version: Some("0.1.0".into()),
            available_version: None,
            selectable: false,
            reason: Some("unable to determine latest release version".into()),
        }]),
        runtimes: Ok(vec![RuntimeProbeSnapshot {
            runtime: "codex".into(),
            kind: FleetRuntimeKind::ProviderCli,
            open_codex_role: None,
            current_version: Some("0.167.0".into()),
            available_version: None,
            selectable: false,
            reason: Some("latest_version_unknown".into()),
            migrate_from: None,
        }]),
        probe_delay: None,
        hang_probe: false,
    }]));
    let updater = FleetUpdater::new(backend.clone());
    let check = updater.check(true, None).await;
    assert!(!check.app_and_servers[0].selectable);
    assert!(!check.runtimes[0].selectable);

    let res = updater
        .apply(vec!["local:server".into()], vec!["local:codex".into()])
        .await;
    assert_eq!(res.succeeded, 0, "unknown version must never fake success");
    assert_eq!(res.failed, 2);
    assert_eq!(res.servers[0].status, FleetApplyItemStatus::Failed);
    assert_eq!(res.runtimes[0].status, FleetApplyItemStatus::Failed);
    assert!(
        backend.trace().is_empty(),
        "non-selectable unknown targets must not invoke apply"
    );
}

#[tokio::test]
async fn fleet_apply_child_only_fails_closed_when_home_missing_or_outdated_and_allows_when_home_current()
 {
    // Case 1: Home is missing/unreachable -> Child-only apply MUST skip Child fail-closed.
    let missing_home_backend = Arc::new(MockFleetBackend::new(vec![MockTargetBehavior {
        target: mk_target("child-1", "child-1", "Child 1", false, &["child-1"]),
        servers: Ok(vec![]),
        runtimes: Ok(vec![mk_opencodex(
            Some(OpenCodexRole::Child),
            "2.97.0",
            "2.98.0",
        )]),
        probe_delay: None,
        hang_probe: false,
    }]));
    let updater1 = FleetUpdater::new(missing_home_backend.clone());
    let res1 = updater1
        .apply(vec![], vec!["child-1:opencodex".into()])
        .await;
    assert!(res1.open_codex_order_enforced);
    assert_eq!(res1.skipped, 1);
    assert_eq!(res1.succeeded, 0);
    assert_eq!(res1.runtimes[0].status, FleetApplyItemStatus::Skipped);
    assert!(
        missing_home_backend.trace().is_empty(),
        "Child must not execute when Home is missing"
    );

    // Case 2: Home exists in fleet but is outdated and NOT selected -> Child-only apply skips fail-closed.
    let outdated_home_backend = Arc::new(MockFleetBackend::new(vec![
        MockTargetBehavior {
            target: mk_target("local", "local", "Home", true, &["local"]),
            servers: Ok(vec![]),
            runtimes: Ok(vec![mk_opencodex(
                Some(OpenCodexRole::Home),
                "2.97.0",
                "2.98.0",
            )]),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("child-1", "child-1", "Child 1", false, &["child-1"]),
            servers: Ok(vec![]),
            runtimes: Ok(vec![mk_opencodex(
                Some(OpenCodexRole::Child),
                "2.97.0",
                "2.98.0",
            )]),
            probe_delay: None,
            hang_probe: false,
        },
    ]));
    let updater2 = FleetUpdater::new(outdated_home_backend.clone());
    let res2 = updater2
        .apply(vec![], vec!["child-1:opencodex".into()])
        .await;
    assert_eq!(res2.skipped, 1);
    assert_eq!(res2.succeeded, 0);
    assert!(
        outdated_home_backend.trace().is_empty(),
        "Child must not execute ahead of an outdated Home"
    );

    // Case 3: Home is confirmed present AND already up to date -> Child-only apply succeeds.
    let current_home_backend = Arc::new(MockFleetBackend::new(vec![
        MockTargetBehavior {
            target: mk_target("local", "local", "Home", true, &["local"]),
            servers: Ok(vec![]),
            runtimes: Ok(vec![mk_opencodex(
                Some(OpenCodexRole::Home),
                "2.98.0",
                "2.98.0",
            )]),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("child-1", "child-1", "Child 1", false, &["child-1"]),
            servers: Ok(vec![]),
            runtimes: Ok(vec![mk_opencodex(
                Some(OpenCodexRole::Child),
                "2.97.0",
                "2.98.0",
            )]),
            probe_delay: None,
            hang_probe: false,
        },
    ]));
    let updater3 = FleetUpdater::new(current_home_backend.clone());
    let res3 = updater3
        .apply(vec![], vec!["child-1:opencodex".into()])
        .await;
    assert_eq!(res3.succeeded, 1);
    assert_eq!(res3.skipped, 0);
    assert_eq!(res3.runtimes[0].status, FleetApplyItemStatus::Updated);
}

#[tokio::test]
async fn opencodex_sync_missing_or_probe_failed_home_fails_closed_without_syncing_children() {
    let backend = Arc::new(MockFleetBackend::new(vec![
        MockTargetBehavior {
            target: mk_target("home-box", "home-box", "Home Box", false, &["home-box"]),
            servers: Ok(vec![]),
            runtimes: Err("ssh connection refused".into()),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("child-1", "child-1", "Child 1", false, &["child-1"]),
            servers: Ok(vec![]),
            runtimes: Ok(vec![mk_opencodex(
                Some(OpenCodexRole::Child),
                "2.98.0",
                "2.98.0",
            )]),
            probe_delay: None,
            hang_probe: false,
        },
    ]));
    let updater = FleetUpdater::new(backend.clone());
    let res = updater.opencodex_sync(None).await;
    assert_eq!(res.home_host, None);
    assert!(
        res.synced_hosts.is_empty(),
        "Children must not sync without confirmed Home"
    );
    assert_eq!(res.models_loaded, 0);
    assert!(
        backend.trace().is_empty(),
        "sync_opencodex must never be called on Children when Home probe failed"
    );
    assert!(
        res.failed_hosts
            .iter()
            .any(|f| f.host == "child-1" && f.role == Some(OpenCodexRole::Child))
    );
    assert!(res.failed_hosts.iter().any(|f| f.host == "home-box"));
}

#[tokio::test]
async fn live_backend_resolves_real_server_and_runtime_versions_from_http_and_fails_closed_when_unknown()
 {
    use axum::{Router, routing::get};

    let app = Router::new()
        .route("/latest", get(|| async { "0.9.5\n" }))
        .route(
            "/{pkg}/latest",
            get(
                |axum::extract::Path(pkg): axum::extract::Path<String>| async move {
                    if pkg == "@openai/codex" || pkg == "@openai%2fcodex" {
                        (
                            axum::http::StatusCode::OK,
                            r#"{"name":"@openai/codex","version":"0.170.0"}"#,
                        )
                    } else {
                        (
                            axum::http::StatusCode::NOT_FOUND,
                            r#"{"error":"not found"}"#,
                        )
                    }
                },
            ),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let base = format!("http://{addr}");
    let backend =
        LiveFleetBackend::new("Local Box", "0.9.0", Some(base.clone()), Arc::new(Vec::new))
            .with_ssh_config_path(None)
            .with_npm_registry_base_url(base)
            .without_updater_fence();

    // Server probe resolves real latest version 0.9.5 vs current 0.9.0 -> selectable = true.
    let local_target = mk_target("local", "local", "Local Box", true, &["local"]);
    let server_snaps = backend.probe_server(&local_target).await.unwrap();
    let host_snap = server_snaps
        .iter()
        .find(|s| s.kind == FleetServerKind::HostServer)
        .expect("host server snap");
    assert_eq!(host_snap.available_version.as_deref(), Some("0.9.5"));
    assert!(host_snap.selectable);
    assert_eq!(host_snap.reason, None);

    // Runtime lookup resolves real npm version for codex; a 404 package reads as an unreachable feed.
    assert_eq!(
        backend.fetch_latest_runtime_version("codex", None).await,
        Ok("0.170.0".to_string())
    );
    assert_eq!(
        backend.fetch_latest_runtime_version("claude", None).await,
        Err(LatestVersionMiss::FeedUnreachable)
    );

    // Apply on unknown-version entry fails closed instead of returning AlreadyCurrent.
    let unknown_entry = FleetRuntimeUpdateEntry {
        id: "local:claude".into(),
        host: "local".into(),
        machine_label: "Local Box".into(),
        runtime: "claude".into(),
        kind: FleetRuntimeKind::ProviderCli,
        open_codex_role: None,
        current_version: Some("1.0.0".into()),
        available_version: None,
        update_available: false,
        selectable: false,
        reason: Some("latest_version_unknown".into()),
        migrate_from: None,
    };
    let err = backend
        .apply_runtime_update(&local_target, &unknown_entry)
        .await
        .unwrap_err();
    assert!(err.contains("unknown"), "unexpected error: {err}");

    server_handle.abort();
}
/// The fleet finds the newest server release as `goat2 update` does: a nightly host feed names
/// it by tag, and a stable base's `latest` may answer with a redirect, as GitHub's
/// `releases/latest/download/latest` does.
#[tokio::test]
async fn the_server_release_comes_from_a_host_feed_or_a_redirecting_latest() {
    use axum::routing::get;
    let tag = "goat2-v0.2.0-nightly.20261204.1";
    let feed = serde_json::json!({
        "schemaVersion": 1,
        "tag": tag,
        "version": "0.2.0-nightly.20261204.1",
        "channel": "nightly",
        "commit": "0".repeat(40),
        "shortSha": "0".repeat(12),
        "sha256sumsUrl": "https://github.com/goat-si/goat2-releases/releases/download/x/SHA256SUMS",
        "archives": {},
    })
    .to_string();
    let app = axum::Router::new()
        .route(
            "/main/feeds/host-nightly.json",
            get(move || {
                let feed = feed.clone();
                async move { feed }
            }),
        )
        .route(
            "/releases/latest/download/latest",
            get(|| async {
                (
                    axum::http::StatusCode::FOUND,
                    [(
                        axum::http::header::LOCATION,
                        // GitHub redirects to a signed asset URL with a query string.
                        "/releases/download/goat2-v0.3.0/latest?X-Amz-Signature=abc&response-content-disposition=attachment",
                    )],
                )
            }),
        )
        .route(
            "/releases/download/goat2-v0.3.0/latest",
            get(|| async { "goat2-v0.3.0\n" }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let nightly = LiveFleetBackend::new(
        "Local Box",
        "goat2-v0.1.0-nightly.20261201.1",
        Some(format!("http://{addr}/main/feeds/host-nightly.json")),
        Arc::new(Vec::new),
    );
    assert_eq!(
        nightly.fetch_latest_server_version().await.as_deref(),
        Some(tag)
    );

    let stable = LiveFleetBackend::new(
        "Local Box",
        "goat2-v0.2.0",
        Some(format!("http://{addr}/releases/latest/download/")),
        Arc::new(Vec::new),
    );
    assert_eq!(
        stable.fetch_latest_server_version().await.as_deref(),
        Some("goat2-v0.3.0")
    );
    server.abort();
}
/// An older GOAT 2 release is never offered as a server update (a stale feed or latest would
/// otherwise roll the host back through an explicit --version); other versions compare as before.
#[test]
fn an_older_release_is_not_an_update() {
    let now = "goat2-v0.2.0-nightly.20261204.2";
    assert!(!is_update_available(
        Some(now),
        Some("goat2-v0.2.0-nightly.20261204.1")
    ));
    assert!(!is_update_available(Some(now), Some("goat2-v0.1.9")));
    assert!(!is_update_available(Some(now), Some(now)));
    assert!(is_update_available(
        Some(now),
        Some("goat2-v0.2.0-nightly.20261205.1")
    ));
    assert!(is_update_available(Some(now), Some("goat2-v0.2.0")));
    assert!(is_update_available(Some("0.0.0+dev"), Some("goat2-v0.1.0")));
    assert!(is_update_available(Some("0.170.0"), Some("0.169.0")));
}

#[tokio::test]
async fn fleet_apply_enforces_hub_before_children_for_servers_including_desktop_app_and_failure() {
    // 1. Hub runs an outdated DesktopApp (.3) + HostServer (.3); user selects only a Child (.3 -> .6).
    //    Child MUST be skipped fail-closed because Hub is still on .3.
    let behaviors = vec![
        MockTargetBehavior {
            target: mk_target("local", "local", "mbp-hub", true, &[]),
            servers: Ok(vec![
                ServerProbeSnapshot {
                    kind: FleetServerKind::DesktopApp,
                    platform: "darwin-arm64".into(),
                    current_version: Some("0.1.0-nightly.20261205.3".into()),
                    available_version: None,
                    selectable: false,
                    reason: Some("managed by desktop app updater".into()),
                },
                mk_server(
                    FleetServerKind::HostServer,
                    "goat2-v0.1.0-nightly.20261205.3",
                    "goat2-v0.1.0-nightly.20261205.6",
                ),
            ]),
            runtimes: Ok(vec![]),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("cc-01", "goat2-pen-cc-01", "cc-01", false, &[]),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "goat2-v0.1.0-nightly.20261205.3",
                "goat2-v0.1.0-nightly.20261205.6",
            )]),
            runtimes: Ok(vec![]),
            probe_delay: None,
            hang_probe: false,
        },
    ];
    let backend = Arc::new(MockFleetBackend::new(behaviors));
    let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
    let res = updater.apply(vec!["cc-01:server".into()], vec![]).await;
    assert_eq!(res.servers.len(), 1);
    assert_eq!(res.servers[0].status, FleetApplyItemStatus::Skipped);
    assert!(
        res.servers[0]
            .error
            .as_deref()
            .unwrap_or("")
            .contains("Hub `local`"),
        "{:?}",
        res.servers[0]
    );
    assert!(
        backend.trace().is_empty(),
        "child server must not run while Hub is behind"
    );

    // 2. Local Hub is already on .6; remote peers (even one with a stale DesktopApp + OpenCodex
    //    Home) are NOT server Hubs and all update cleanly in the same pass.
    let ordered_behaviors = vec![
        MockTargetBehavior {
            target: mk_target("local", "local", "mbp-hub", true, &[]),
            servers: Ok(vec![ServerProbeSnapshot {
                kind: FleetServerKind::HostServer,
                platform: "darwin-arm64".into(),
                current_version: Some("goat2-v0.1.0-nightly.20261205.6".into()),
                available_version: Some("goat2-v0.1.0-nightly.20261205.6".into()),
                selectable: false,
                reason: Some("up_to_date".into()),
            }]),
            runtimes: Ok(vec![]),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target(
                "mac-studio",
                "goat2-pen-mac-studio",
                "mac-studio",
                false,
                &[],
            ),
            servers: Ok(vec![
                ServerProbeSnapshot {
                    selectable: false,
                    reason: Some("managed by desktop app updater".into()),
                    ..mk_server(
                        FleetServerKind::DesktopApp,
                        "0.1.0-nightly.20261205.1",
                        "0.1.0-nightly.20261205.1",
                    )
                },
                mk_server(
                    FleetServerKind::HostServer,
                    "goat2-v0.1.0-nightly.20261205.3",
                    "goat2-v0.1.0-nightly.20261205.6",
                ),
            ]),
            runtimes: Ok(vec![mk_opencodex(
                Some(OpenCodexRole::Home),
                "0.1.0",
                "0.2.0",
            )]),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("cc-01", "goat2-pen-cc-01", "cc-01", false, &[]),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "goat2-v0.1.0-nightly.20261205.3",
                "goat2-v0.1.0-nightly.20261205.6",
            )]),
            runtimes: Ok(vec![]),
            probe_delay: None,
            hang_probe: false,
        },
    ];
    let ordered_backend = Arc::new(MockFleetBackend::new(ordered_behaviors));
    let ordered_updater = FleetUpdater::new(Arc::clone(&ordered_backend) as Arc<dyn FleetBackend>);
    let ordered_res = ordered_updater
        .apply(
            vec!["cc-01:server".into(), "mac-studio:server".into()],
            vec![],
        )
        .await;
    assert_eq!(
        (
            ordered_res.succeeded,
            ordered_res.failed,
            ordered_res.skipped
        ),
        (2, 0, 0),
        "{ordered_res:?}"
    );
    let mut events = ordered_backend.trace();
    events.sort();
    assert_eq!(
        events,
        vec!["server:cc-01:server", "server:mac-studio:server"],
        "both remote servers must update when local Hub is current"
    );

    // 2b. This machine as the Hub: its new server is only staged until it restarts after the apply, so the Child
    // waits for the next apply (audit R1 P1).
    let staged_behaviors = vec![
        MockTargetBehavior {
            target: mk_target("local", "local", "hub", true, &[]),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "goat2-v0.1.0-nightly.20261205.3",
                "goat2-v0.1.0-nightly.20261205.6",
            )]),
            runtimes: Ok(vec![]),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("cc-01", "goat2-pen-cc-01", "cc-01", false, &[]),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "goat2-v0.1.0-nightly.20261205.3",
                "goat2-v0.1.0-nightly.20261205.6",
            )]),
            runtimes: Ok(vec![]),
            probe_delay: None,
            hang_probe: false,
        },
    ];
    let staged_backend = Arc::new(MockFleetBackend::new(staged_behaviors));
    let staged_updater = FleetUpdater::new(Arc::clone(&staged_backend) as Arc<dyn FleetBackend>);
    let staged_res = staged_updater
        .apply(vec!["cc-01:server".into(), "local:server".into()], vec![])
        .await;
    assert_eq!(staged_res.servers[1].status, FleetApplyItemStatus::Updated);
    assert_eq!(staged_res.servers[0].status, FleetApplyItemStatus::Skipped);
    assert!(
        staged_res.servers[0]
            .error
            .as_deref()
            .unwrap_or("")
            .contains("restarts onto its new server"),
        "{:?}",
        staged_res.servers[0]
    );
    assert_eq!(staged_backend.trace(), vec!["server:local:server"]);

    // 3. Hub server fails -> Child server is skipped fail-closed and never executes.
    let fail_behaviors = vec![
        MockTargetBehavior {
            target: mk_target("local", "local", "hub", true, &[]),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "goat2-v0.1.0-nightly.20261205.3",
                "goat2-v0.1.0-nightly.20261205.6",
            )]),
            runtimes: Ok(vec![]),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("cc-01", "goat2-pen-cc-01", "cc-01", false, &[]),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "goat2-v0.1.0-nightly.20261205.3",
                "goat2-v0.1.0-nightly.20261205.6",
            )]),
            runtimes: Ok(vec![]),
            probe_delay: None,
            hang_probe: false,
        },
    ];
    let fail_backend = Arc::new(MockFleetBackend::new(fail_behaviors));
    fail_backend.set_server_outcome("local:server", Err("ed25519 cap exceeded".into()));
    let fail_updater = FleetUpdater::new(Arc::clone(&fail_backend) as Arc<dyn FleetBackend>);
    let fail_res = fail_updater
        .apply(vec!["local:server".into(), "cc-01:server".into()], vec![])
        .await;
    assert_eq!(fail_res.failed, 1);
    assert_eq!(fail_res.skipped, 1);
    assert_eq!(fail_res.servers[1].status, FleetApplyItemStatus::Skipped);
    assert_eq!(fail_backend.trace(), vec!["server:local:server"]);
}

#[tokio::test]
async fn fleet_apply_empty_hub_hosts_fails_closed_for_remote_child() {
    // Local Hub probe fails so snapshot has only remote child server and hub_hosts is empty.
    // Remote child MUST NOT be promoted to hub_servers or updated without Hub confirmation.
    let behaviors = vec![
        MockTargetBehavior {
            target: mk_target("local", "local", "mbp-hub", true, &[]),
            servers: Err("local hub probe timed out".into()),
            runtimes: Err("local hub probe timed out".into()),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("cc-01", "goat2-pen-cc-01", "cc-01", false, &[]),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "goat2-v0.1.0-nightly.20261205.3",
                "goat2-v0.1.0-nightly.20261205.6",
            )]),
            runtimes: Ok(vec![]),
            probe_delay: None,
            hang_probe: false,
        },
    ];
    let backend = Arc::new(MockFleetBackend::new(behaviors));
    let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
    let res = updater.apply(vec!["cc-01:server".into()], vec![]).await;
    assert_eq!(res.servers.len(), 1);
    assert_eq!(res.succeeded, 0, "remote child must not update without Hub");
    assert_eq!(res.skipped, 1);
    assert_eq!(res.servers[0].status, FleetApplyItemStatus::Skipped);
    let err = res.servers[0].error.as_deref().unwrap_or("");
    assert!(
        err.contains("Hub") && err.contains("unavailable"),
        "expected fail-closed Hub unavailable reason, got: {err}"
    );
    assert!(
        backend.trace().is_empty(),
        "remote child apply must not execute when Hub status is unavailable: {:?}",
        backend.trace()
    );
}

#[tokio::test]
async fn fleet_apply_blank_or_none_child_available_version_fails_closed() {
    // 1. Outdated Hub + selectable remote child with whitespace-only available_version.
    let blank_behaviors = vec![
        MockTargetBehavior {
            target: mk_target("local", "local", "mbp-hub", true, &[]),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "goat2-v0.1.0-nightly.20261205.3",
                "goat2-v0.1.0-nightly.20261205.6",
            )]),
            runtimes: Ok(vec![]),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("cc-01", "goat2-pen-cc-01", "cc-01", false, &[]),
            servers: Ok(vec![ServerProbeSnapshot {
                kind: FleetServerKind::HostServer,
                platform: "linux-x64".into(),
                current_version: Some("goat2-v0.1.0-nightly.20261205.3".into()),
                available_version: Some("   ".into()),
                selectable: true,
                reason: None,
            }]),
            runtimes: Ok(vec![]),
            probe_delay: None,
            hang_probe: false,
        },
    ];
    let blank_backend = Arc::new(MockFleetBackend::new(blank_behaviors));
    let blank_updater = FleetUpdater::new(Arc::clone(&blank_backend) as Arc<dyn FleetBackend>);
    let blank_res = blank_updater
        .apply(vec!["cc-01:server".into()], vec![])
        .await;
    assert_eq!(blank_res.servers.len(), 1);
    assert_eq!(
        blank_res.succeeded, 0,
        "blank available_version child must fail closed: {:?}",
        blank_res.servers[0]
    );
    assert!(
        matches!(
            blank_res.servers[0].status,
            FleetApplyItemStatus::Skipped | FleetApplyItemStatus::Failed
        ),
        "{:?}",
        blank_res.servers[0]
    );
    assert!(
        blank_backend.trace().is_empty(),
        "blank available_version child must not execute: {:?}",
        blank_backend.trace()
    );

    // 2. Outdated Hub + selectable remote child with None available_version.
    let none_behaviors = vec![
        MockTargetBehavior {
            target: mk_target("local", "local", "mbp-hub", true, &[]),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "goat2-v0.1.0-nightly.20261205.3",
                "goat2-v0.1.0-nightly.20261205.6",
            )]),
            runtimes: Ok(vec![]),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("cc-01", "goat2-pen-cc-01", "cc-01", false, &[]),
            servers: Ok(vec![ServerProbeSnapshot {
                kind: FleetServerKind::HostServer,
                platform: "linux-x64".into(),
                current_version: Some("goat2-v0.1.0-nightly.20261205.3".into()),
                available_version: None,
                selectable: true,
                reason: None,
            }]),
            runtimes: Ok(vec![]),
            probe_delay: None,
            hang_probe: false,
        },
    ];
    let none_backend = Arc::new(MockFleetBackend::new(none_behaviors));
    let none_updater = FleetUpdater::new(Arc::clone(&none_backend) as Arc<dyn FleetBackend>);
    let none_res = none_updater
        .apply(vec!["cc-01:server".into()], vec![])
        .await;
    assert_eq!(none_res.succeeded, 0);
    assert!(none_backend.trace().is_empty());

    // 3. Direct child-barrier check: blank and None child target versions fail closed even if
    //    reached directly with a known up-to-date Hub host.
    let hub_hosts: HashSet<String> = ["local".to_owned()].into_iter().collect();
    let hub_entries = vec![FleetServerUpdateEntry {
        id: "local:server".into(),
        host: "local".into(),
        machine_label: "mbp-hub".into(),
        platform: "darwin-arm64".into(),
        is_local: true,
        is_home: false,
        kind: FleetServerKind::HostServer,
        current_version: Some("goat2-v0.1.0-nightly.20261205.6".into()),
        available_version: Some("goat2-v0.1.0-nightly.20261205.6".into()),
        update_available: false,
        selectable: false,
        reason: Some("up_to_date".into()),
    }];
    let updated_hub_versions = HashMap::new();
    for avail in [None, Some("".to_owned()), Some("   \t ".to_owned())] {
        let child_entry = FleetServerUpdateEntry {
            id: "cc-01:server".into(),
            host: "goat2-pen-cc-01".into(),
            machine_label: "cc-01".into(),
            platform: "linux-x64".into(),
            is_local: false,
            is_home: false,
            kind: FleetServerKind::HostServer,
            current_version: Some("goat2-v0.1.0-nightly.20261205.3".into()),
            available_version: avail.clone(),
            update_available: false,
            selectable: true,
            reason: None,
        };
        let reason = child_server_hub_block_reason(
            &child_entry,
            &hub_hosts,
            None,
            &hub_entries,
            &updated_hub_versions,
        );
        assert_eq!(
            reason.as_deref(),
            Some("child target version unknown; cannot verify Hub-first ordering"),
            "expected fail-closed barrier for available_version={avail:?}"
        );
    }
}

#[tokio::test]
async fn fleet_apply_local_only_standalone_server_succeeds_without_hub_block() {
    let behaviors = vec![MockTargetBehavior {
        target: mk_target("local", "local", "Local Box", true, &[]),
        servers: Ok(vec![mk_server(
            FleetServerKind::HostServer,
            "goat2-v0.1.0-nightly.20261205.3",
            "goat2-v0.1.0-nightly.20261205.6",
        )]),
        runtimes: Ok(vec![]),
        probe_delay: None,
        hang_probe: false,
    }];
    let backend = Arc::new(MockFleetBackend::new(behaviors));
    let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
    let res = updater.apply(vec!["local:server".into()], vec![]).await;
    assert_eq!(res.succeeded, 1);
    assert_eq!(res.failed, 0);
    assert_eq!(res.skipped, 0);
    assert_eq!(res.servers[0].status, FleetApplyItemStatus::Updated);
    assert_eq!(backend.trace(), vec!["server:local:server"]);
}

/// Audit R1/R2 P1: while a server updater (the Update dialog's or automatic updates') may still restart this
/// machine, no other update starts here.
#[tokio::test]
async fn no_update_starts_while_this_machine_restarts_onto_its_new_server() {
    let _serial = crate::service::auto_update::CLAIM_TEST_LOCK.lock().await;
    let backend = LiveFleetBackend::new("box", "1.0.0", None, Arc::new(Vec::new));
    let target = mk_target("local", "local", "box", true, &[]);
    let server = build_server_entry(
        &target,
        mk_server(FleetServerKind::HostServer, "1.0.0", "1.1.0"),
    );
    let runtime = build_runtime_entry(&target, mk_cli("codex", "0.1.0", "0.2.0"));
    let claim = crate::service::auto_update::claim_server_updater().unwrap();
    for refused in [
        backend.apply_server_update(&target, &server).await,
        backend.apply_runtime_update(&target, &runtime).await,
    ] {
        let err = refused.unwrap_err();
        assert!(err.contains("server update is still running"), "{err}");
    }
    drop(claim);
    // Nothing staged: starting the restart is a no-op that claims nothing.
    assert_eq!(backend.start_staged_server_update(false).await, Ok(()));
    assert!(!crate::service::auto_update::server_updater_running());
}

#[tokio::test]
async fn child_server_hub_block_reason_gates_on_host_server_not_stale_desktop_app() {
    // 1. Direct check: Hub HostServer is current (.3) while an unopened DesktopApp on disk is stale
    //    (20261205.6). Child server (.2 -> .3) must NOT be blocked by the stale DesktopApp.
    let hub_hosts: HashSet<String> = ["local".to_owned()].into_iter().collect();
    let app_and_servers = vec![
        FleetServerUpdateEntry {
            id: "local:desktop".into(),
            host: "local".into(),
            machine_label: "mbp-hub".into(),
            platform: "darwin-arm64".into(),
            is_local: true,
            is_home: false,
            kind: FleetServerKind::DesktopApp,
            current_version: Some("0.1.0-nightly.20261205.6".into()),
            available_version: None,
            update_available: false,
            selectable: false,
            reason: Some("managed by desktop app updater".into()),
        },
        FleetServerUpdateEntry {
            id: "local:server".into(),
            host: "local".into(),
            machine_label: "mbp-hub".into(),
            platform: "darwin-arm64".into(),
            is_local: true,
            is_home: false,
            kind: FleetServerKind::HostServer,
            current_version: Some("goat2-v0.1.0-nightly.20261208.3".into()),
            available_version: Some("goat2-v0.1.0-nightly.20261208.3".into()),
            update_available: false,
            selectable: false,
            reason: Some("up_to_date".into()),
        },
    ];
    let child_entry = FleetServerUpdateEntry {
        id: "cc-01:server".into(),
        host: "goat2-pen-cc-01".into(),
        machine_label: "cc-01".into(),
        platform: "linux-x64".into(),
        is_local: false,
        is_home: false,
        kind: FleetServerKind::HostServer,
        current_version: Some("goat2-v0.1.0-nightly.20261208.2".into()),
        available_version: Some("goat2-v0.1.0-nightly.20261208.3".into()),
        update_available: true,
        selectable: true,
        reason: None,
    };
    let updated_hub_versions = HashMap::new();
    let reason = child_server_hub_block_reason(
        &child_entry,
        &hub_hosts,
        None,
        &app_and_servers,
        &updated_hub_versions,
    );
    assert_eq!(
        reason, None,
        "stale DesktopApp on Hub must not block Child when Hub HostServer is current"
    );

    // 2. Fallback: when Hub has ONLY a stale DesktopApp row and NO HostServer row, fail closed.
    let desktop_only = vec![app_and_servers[0].clone()];
    let fallback_reason = child_server_hub_block_reason(
        &child_entry,
        &hub_hosts,
        None,
        &desktop_only,
        &updated_hub_versions,
    );
    assert!(
        fallback_reason
            .as_deref()
            .is_some_and(|r| r.contains("Hub `local` (desktop)")),
        "DesktopApp-only Hub must still fail closed when behind: {fallback_reason:?}"
    );

    // 3. End-to-end apply with stale local DesktopApp + current local HostServer updates Child.
    let behaviors = vec![
        MockTargetBehavior {
            target: mk_target("local", "local", "mbp-hub", true, &[]),
            servers: Ok(vec![
                ServerProbeSnapshot {
                    kind: FleetServerKind::DesktopApp,
                    platform: "darwin-arm64".into(),
                    current_version: Some("0.1.0-nightly.20261205.6".into()),
                    available_version: None,
                    selectable: false,
                    reason: Some("managed by desktop app updater".into()),
                },
                ServerProbeSnapshot {
                    kind: FleetServerKind::HostServer,
                    platform: "darwin-arm64".into(),
                    current_version: Some("goat2-v0.1.0-nightly.20261208.3".into()),
                    available_version: Some("goat2-v0.1.0-nightly.20261208.3".into()),
                    selectable: false,
                    reason: Some("up_to_date".into()),
                },
            ]),
            runtimes: Ok(vec![]),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("cc-01", "goat2-pen-cc-01", "cc-01", false, &[]),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "goat2-v0.1.0-nightly.20261208.2",
                "goat2-v0.1.0-nightly.20261208.3",
            )]),
            runtimes: Ok(vec![]),
            probe_delay: None,
            hang_probe: false,
        },
    ];
    let backend = Arc::new(MockFleetBackend::new(behaviors));
    let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
    let res = updater.apply(vec!["cc-01:server".into()], vec![]).await;
    assert_eq!(
        (res.succeeded, res.failed, res.skipped),
        (1, 0, 0),
        "{res:?}"
    );
    assert_eq!(res.servers[0].status, FleetApplyItemStatus::Updated);
    assert_eq!(backend.trace(), vec!["server:cc-01:server"]);
}

#[tokio::test]
async fn remote_opencodex_home_and_desktop_app_cannot_bypass_outdated_local_hub() {
    // Local Hub is still on .2 while mac-studio (remote OpenCodex Home + DesktopApp) and cc-01
    // offer .2 -> .3. Neither remote server may bypass the outdated local Hub.
    let behaviors = vec![
        MockTargetBehavior {
            target: mk_target("local", "local", "mbp-hub", true, &[]),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "goat2-v0.1.0-nightly.20261208.2",
                "goat2-v0.1.0-nightly.20261208.3",
            )]),
            runtimes: Ok(vec![]),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target(
                "mac-studio",
                "goat2-pen-mac-studio",
                "mac-studio",
                false,
                &[],
            ),
            servers: Ok(vec![
                ServerProbeSnapshot {
                    kind: FleetServerKind::DesktopApp,
                    platform: "darwin-arm64".into(),
                    current_version: Some("0.1.0-nightly.20261205.6".into()),
                    available_version: None,
                    selectable: false,
                    reason: Some("managed by desktop app updater".into()),
                },
                mk_server(
                    FleetServerKind::HostServer,
                    "goat2-v0.1.0-nightly.20261208.2",
                    "goat2-v0.1.0-nightly.20261208.3",
                ),
            ]),
            runtimes: Ok(vec![mk_opencodex(
                Some(OpenCodexRole::Home),
                "0.1.0",
                "0.2.0",
            )]),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("cc-01", "goat2-pen-cc-01", "cc-01", false, &[]),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "goat2-v0.1.0-nightly.20261208.2",
                "goat2-v0.1.0-nightly.20261208.3",
            )]),
            runtimes: Ok(vec![]),
            probe_delay: None,
            hang_probe: false,
        },
    ];
    let backend = Arc::new(MockFleetBackend::new(behaviors));
    let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
    let res = updater
        .apply(
            vec!["mac-studio:server".into(), "cc-01:server".into()],
            vec![],
        )
        .await;
    assert_eq!(
        (res.succeeded, res.failed, res.skipped),
        (0, 0, 2),
        "outdated local Hub must block mac-studio and cc-01: {res:?}"
    );
    assert!(
        backend.trace().is_empty(),
        "no remote server may run while local Hub is behind: {:?}",
        backend.trace()
    );
}

#[tokio::test]
async fn service_owner_does_not_emit_ghost_desktop_app_row_from_disk_bundle() {
    use crate::config::HostOwner;

    let apps = tempfile::tempdir().expect("tempdir");
    let app = apps.path().join("GOAT 2 (Nightly).app");
    std::fs::create_dir_all(app.join("Contents")).expect("bundle");
    std::fs::write(
        app.join("Contents/Info.plist"),
        "<dict><key>CFBundleShortVersionString</key><string>0.1.0-nightly.20261205.6</string></dict>",
    )
    .expect("plist");

    // 1. Direct helper: headless `service` owner ignores the on-disk `.app` bundle.
    assert_eq!(
        live_backend_ops::resolve_local_desktop_snapshot(
            HostOwner::Service,
            Some(&app),
            None,
            "darwin-arm64",
        )
        .await,
        None,
        "headless service host must not emit a ghost DesktopApp row from disk"
    );

    // 2. App-owned host still reports the installed `.app` bundle and its Info.plist version.
    let app_snap = live_backend_ops::resolve_local_desktop_snapshot(
        HostOwner::App,
        Some(&app),
        None,
        "darwin-arm64",
    )
    .await
    .expect("app-owned host reports installed DesktopApp");
    assert_eq!(app_snap.kind, FleetServerKind::DesktopApp);
    assert_eq!(
        app_snap.current_version.as_deref(),
        Some("0.1.0-nightly.20261205.6")
    );
    assert!(!app_snap.selectable);

    // 3. Explicitly injected `GOAT_DESKTOP_APP_VERSION` still reports DesktopApp.
    let env_snap = live_backend_ops::resolve_local_desktop_snapshot(
        HostOwner::Service,
        Some(&app),
        Some("0.1.0-nightly.20261208.3".into()),
        "darwin-arm64",
    )
    .await
    .expect("explicit GOAT_DESKTOP_APP_VERSION reports DesktopApp");
    assert_eq!(
        env_snap.current_version.as_deref(),
        Some("0.1.0-nightly.20261208.3")
    );

    // 4. End-to-end LiveFleetBackend::probe_server on local target: Service emits only HostServer,
    //    App emits DesktopApp + HostServer.
    //    `probe_server` reads `GOAT_DESKTOP_APP_VERSION` from this process, so the expected rows
    //    follow it: an injected version always reports a DesktopApp row with that version.
    let injected = std::env::var("GOAT_DESKTOP_APP_VERSION")
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty());
    let local_target = mk_target("local", "local", "mac-studio", true, &["local"]);
    let service_backend = LiveFleetBackend::new(
        "mac-studio",
        "0.1.0-nightly.20261208.3",
        None,
        Arc::new(Vec::new),
    )
    .with_ssh_config_path(None)
    .with_host_owner(HostOwner::Service)
    .with_desktop_app_path(Some(app.clone()));
    let service_snaps = service_backend
        .probe_server(&local_target)
        .await
        .expect("service probe_server");
    let service_desktop: Vec<Option<&str>> = service_snaps
        .iter()
        .filter(|s| s.kind == FleetServerKind::DesktopApp)
        .map(|s| s.current_version.as_deref())
        .collect();
    assert_eq!(
        service_desktop,
        injected
            .as_deref()
            .map(Some)
            .into_iter()
            .collect::<Vec<_>>(),
        "headless service LiveFleetBackend reports DesktopApp only from GOAT_DESKTOP_APP_VERSION, never from the bundle on disk: {service_snaps:?}"
    );
    assert!(
        service_snaps
            .iter()
            .any(|s| s.kind == FleetServerKind::HostServer),
        "service LiveFleetBackend still emits HostServer: {service_snaps:?}"
    );

    let app_backend = LiveFleetBackend::new(
        "mbp-hub",
        "0.1.0-nightly.20261208.3",
        None,
        Arc::new(Vec::new),
    )
    .with_ssh_config_path(None)
    .with_host_owner(HostOwner::App)
    .with_desktop_app_path(Some(app));
    let app_snaps = app_backend
        .probe_server(&local_target)
        .await
        .expect("app probe_server");
    let desktop = app_snaps
        .iter()
        .find(|s| s.kind == FleetServerKind::DesktopApp)
        .expect("app-owned LiveFleetBackend emits DesktopApp");
    assert_eq!(
        desktop.current_version.as_deref(),
        Some(injected.as_deref().unwrap_or("0.1.0-nightly.20261205.6"))
    );
}

#[tokio::test]
async fn remote_server_apply_after_remote_filtered_check_reads_current_local_hub() {
    // The person checks only cc-01, then updates it. The cached check holds no local row, so the
    // apply must probe this machine again instead of skipping cc-01 for a missing Hub.
    let behaviors = vec![
        MockTargetBehavior {
            target: mk_target("local", "local", "mbp-hub", true, &[]),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "goat2-v0.1.0-nightly.20261208.3",
                "goat2-v0.1.0-nightly.20261208.3",
            )]),
            runtimes: Ok(vec![]),
            probe_delay: None,
            hang_probe: false,
        },
        MockTargetBehavior {
            target: mk_target("cc-01", "goat2-pen-cc-01", "cc-01", false, &[]),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "goat2-v0.1.0-nightly.20261208.2",
                "goat2-v0.1.0-nightly.20261208.3",
            )]),
            runtimes: Ok(vec![]),
            probe_delay: None,
            hang_probe: false,
        },
    ];
    let backend = Arc::new(MockFleetBackend::new(behaviors));
    let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
    let checked = updater.check(false, Some(vec!["cc-01".into()])).await;
    assert!(
        checked.app_and_servers.iter().all(|s| !s.is_local),
        "the filtered check covers cc-01 only: {checked:?}"
    );
    let res = updater.apply(vec!["cc-01:server".into()], vec![]).await;
    assert_eq!(
        (res.succeeded, res.failed, res.skipped),
        (1, 0, 0),
        "cc-01 updates once the local Hub is known current: {res:?}"
    );
}

/// What the Update dialog's applies read about thread activity (#4750), with counters.
struct ActivityFake {
    local_idle: bool,
    local_busy: Option<u32>,
    remote: HashMap<String, Option<u32>>,
    holds_alive: Arc<std::sync::atomic::AtomicUsize>,
    reads: std::sync::atomic::AtomicUsize,
}

struct HoldToken(Arc<std::sync::atomic::AtomicUsize>);

impl Drop for HoldToken {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[async_trait::async_trait]
impl ActivityReader for ActivityFake {
    fn hold_local(&self) -> Option<Box<dyn Send + Sync>> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.local_idle.then(|| {
            self.holds_alive.fetch_add(1, Ordering::SeqCst);
            Box::new(HoldToken(Arc::clone(&self.holds_alive))) as Box<dyn Send + Sync>
        })
    }
    fn hold_local_now(&self) -> Option<Box<dyn Send + Sync>> {
        self.holds_alive.fetch_add(1, Ordering::SeqCst);
        Some(Box::new(HoldToken(Arc::clone(&self.holds_alive))))
    }
    fn local_busy(&self) -> Option<u32> {
        self.local_busy
    }
    async fn machine_busy(&self, target_id: &str) -> Option<u32> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.remote.get(target_id).copied().flatten()
    }
}

fn four_machines() -> Vec<MockTargetBehavior> {
    let machine = |id: &str, local: bool, runtime: &str| MockTargetBehavior {
        target: mk_target(id, id, id, local, &[]),
        servers: Ok(vec![]),
        runtimes: Ok(vec![mk_cli(runtime, "1.0.0", "1.1.0")]),
        probe_delay: None,
        hang_probe: false,
    };
    vec![
        machine("local", true, "codex"),
        machine("busy-box", false, "claude"),
        machine("ssh-box", false, "claude"),
        machine("idle-box", false, "claude"),
    ]
}

const FOUR_ROWS: [&str; 4] = [
    "local:codex",
    "busy-box:claude",
    "ssh-box:claude",
    "idle-box:claude",
];

/// #4750: the Update dialog's apply leaves rows on a working machine (or one whose activity cannot be
/// read) waiting, with the reason and the thread count; "Force update now" runs them all; automatic
/// updates keep their own gate and are not held here.
#[tokio::test]
async fn the_dialogs_apply_waits_for_idle_machines_unless_forced() {
    let fake = Arc::new(ActivityFake {
        local_idle: false,
        local_busy: Some(3),
        remote: HashMap::from([
            ("busy-box".to_owned(), Some(2)),
            ("ssh-box".to_owned(), None),
            ("idle-box".to_owned(), Some(0)),
        ]),
        holds_alive: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        reads: std::sync::atomic::AtomicUsize::new(0),
    });
    let backend = Arc::new(MockFleetBackend::new(four_machines()));
    let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
    updater.set_activity_reader(Arc::clone(&fake) as Arc<dyn ActivityReader>);
    let rows = || {
        FOUR_ROWS
            .iter()
            .map(|s| (*s).to_owned())
            .collect::<Vec<_>>()
    };

    let result = updater.apply(vec![], rows()).await;
    let by_id = |id: &str| result.runtimes.iter().find(|r| r.id == id).unwrap().clone();
    let waiting = |id: &str| by_id(id).waiting.unwrap_or_else(|| panic!("{id} ran"));
    assert_eq!(waiting("local:codex").busy_threads, Some(3));
    assert_eq!(waiting("busy-box:claude").busy_threads, Some(2));
    assert_eq!(
        waiting("busy-box:claude").reason,
        goat2_contracts::FleetApplyWaitReasonKnown::Busy.into()
    );
    assert_eq!(
        waiting("ssh-box:claude").reason,
        goat2_contracts::FleetApplyWaitReasonKnown::ActivityUnknown.into()
    );
    for id in ["local:codex", "busy-box:claude", "ssh-box:claude"] {
        let item = by_id(id);
        assert_eq!(item.status, FleetApplyItemStatus::Skipped, "{id}");
        assert!(
            item.error
                .as_deref()
                .unwrap_or("")
                .contains("Force update now"),
            "{item:?}"
        );
    }
    assert_eq!(
        by_id("idle-box:claude").status,
        FleetApplyItemStatus::Updated
    );
    assert!(by_id("idle-box:claude").waiting.is_none());

    let reads = fake.reads.load(Ordering::SeqCst);
    let forced = updater.apply_with(vec![], rows(), true).await;
    assert!(
        forced
            .runtimes
            .iter()
            .all(|r| r.status == FleetApplyItemStatus::Updated && r.waiting.is_none()),
        "{forced:?}"
    );
    assert_eq!(
        fake.reads.load(Ordering::SeqCst),
        reads,
        "a forced apply read no activity"
    );

    let automatic = updater
        .apply_expecting(vec![], rows(), &HashMap::new())
        .await;
    assert!(automatic.runtimes.iter().all(|r| r.waiting.is_none()));
    assert_eq!(
        fake.reads.load(Ordering::SeqCst),
        reads,
        "automatic updates gate themselves"
    );
}

/// #4750: an idle machine's own rows run under the admission hold, released when the apply ends.
#[tokio::test]
async fn this_machines_rows_run_under_the_admission_hold() {
    let holds_alive = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let fake = Arc::new(ActivityFake {
        local_idle: true,
        local_busy: Some(0),
        remote: HashMap::new(),
        holds_alive: Arc::clone(&holds_alive),
        reads: std::sync::atomic::AtomicUsize::new(0),
    });
    let backend = Arc::new(MockFleetBackend::new(four_machines()));
    backend.set_runtime_delay("local:codex", Duration::from_millis(300));
    let updater = Arc::new(FleetUpdater::new(
        Arc::clone(&backend) as Arc<dyn FleetBackend>
    ));
    updater.set_activity_reader(Arc::clone(&fake) as Arc<dyn ActivityReader>);
    let running = {
        let updater = Arc::clone(&updater);
        tokio::spawn(async move { updater.apply(vec![], vec!["local:codex".to_owned()]).await })
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while holds_alive.load(Ordering::SeqCst) == 0 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(
        holds_alive.load(Ordering::SeqCst),
        1,
        "no hold while the row ran"
    );
    let result = running.await.unwrap();
    assert_eq!(result.runtimes[0].status, FleetApplyItemStatus::Updated);
    // Released once the backend says nothing this apply started here still runs (the mock: at once).
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while holds_alive.load(Ordering::SeqCst) != 0 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(
        holds_alive.load(Ordering::SeqCst),
        0,
        "the hold was never released"
    );
}

/// #4768: a person's forced apply waits for no thread, but no new run starts on this machine while
/// its rows run and settle (a forced server restart would cut it); the hold needs no idle machine.
#[tokio::test]
async fn a_forced_apply_still_closes_admission_while_this_machines_rows_run() {
    let holds_alive = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let fake = Arc::new(ActivityFake {
        local_idle: false,
        local_busy: Some(4),
        remote: HashMap::new(),
        holds_alive: Arc::clone(&holds_alive),
        reads: std::sync::atomic::AtomicUsize::new(0),
    });
    let backend = Arc::new(MockFleetBackend::new(four_machines()));
    backend.set_runtime_delay("local:codex", Duration::from_millis(300));
    let updater = Arc::new(FleetUpdater::new(
        Arc::clone(&backend) as Arc<dyn FleetBackend>
    ));
    updater.set_activity_reader(Arc::clone(&fake) as Arc<dyn ActivityReader>);
    let running = {
        let updater = Arc::clone(&updater);
        tokio::spawn(async move {
            updater
                .apply_with(vec![], vec!["local:codex".to_owned()], true)
                .await
        })
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while holds_alive.load(Ordering::SeqCst) == 0 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(
        holds_alive.load(Ordering::SeqCst),
        1,
        "no hold under the forced apply"
    );
    let result = running.await.unwrap();
    assert_eq!(result.runtimes[0].status, FleetApplyItemStatus::Updated);
    assert_eq!(
        fake.reads.load(Ordering::SeqCst),
        0,
        "a forced apply reads no activity"
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while holds_alive.load(Ordering::SeqCst) != 0 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(
        holds_alive.load(Ordering::SeqCst),
        0,
        "the hold was never released"
    );
}

/// #4750 review: the admission hold outlives an apply that is cancelled after its update started (or an update GOAT
/// stopped waiting for), and is released only once the backend says this machine's own updates ended.
#[tokio::test]
async fn a_cancelled_apply_keeps_admission_closed_until_its_updates_end() {
    let holds_alive = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let fake = Arc::new(ActivityFake {
        local_idle: true,
        local_busy: Some(0),
        remote: HashMap::new(),
        holds_alive: Arc::clone(&holds_alive),
        reads: std::sync::atomic::AtomicUsize::new(0),
    });
    let backend = Arc::new(MockFleetBackend::new(four_machines()));
    backend.set_runtime_delay("local:codex", Duration::from_secs(30));
    let settled = Arc::new(Notify::new());
    *backend.settle_gate.lock().unwrap() = Some(Arc::clone(&settled));
    let updater = Arc::new(FleetUpdater::new(
        Arc::clone(&backend) as Arc<dyn FleetBackend>
    ));
    updater.set_activity_reader(Arc::clone(&fake) as Arc<dyn ActivityReader>);
    let running = {
        let updater = Arc::clone(&updater);
        tokio::spawn(async move { updater.apply(vec![], vec!["local:codex".to_owned()]).await })
    };
    let wait_for = |want: usize| {
        let holds_alive = Arc::clone(&holds_alive);
        async move {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            while holds_alive.load(Ordering::SeqCst) != want
                && tokio::time::Instant::now() < deadline
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            holds_alive.load(Ordering::SeqCst)
        }
    };
    assert_eq!(wait_for(1).await, 1, "the row never ran under the hold");
    running.abort();
    let _ = running.await;
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        holds_alive.load(Ordering::SeqCst),
        1,
        "the hold was dropped with the apply"
    );
    settled.notify_one();
    assert_eq!(
        wait_for(0).await,
        0,
        "the hold outlived this machine's updates"
    );
}

/// #4768: a Hub restarting onto its new server records the Child servers it skipped, before the
/// restart; once it runs the new version, the restarted host applies them (and never the Hub again),
/// and removes the journal. A Hub that came back on its old version drops the journal instead.
#[tokio::test]
async fn child_servers_skipped_for_a_hub_restart_are_applied_once_the_hub_is_back() {
    const OLD: &str = "goat2-v0.1.0-nightly.20261205.3";
    const NEW: &str = "goat2-v0.1.0-nightly.20261205.6";
    let machines = |hub_current: &str| {
        vec![
            MockTargetBehavior {
                target: mk_target("local", "local", "hub", true, &[]),
                servers: Ok(vec![mk_server(
                    FleetServerKind::HostServer,
                    hub_current,
                    NEW,
                )]),
                runtimes: Ok(vec![]),
                probe_delay: None,
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target("cc-01", "goat2-pen-cc-01", "cc-01", false, &[]),
                servers: Ok(vec![mk_server(FleetServerKind::HostServer, OLD, NEW)]),
                runtimes: Ok(vec![]),
                probe_delay: None,
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target("mac-studio", "mac-studio", "mac-studio", false, &[]),
                servers: Ok(vec![mk_server(FleetServerKind::HostServer, OLD, NEW)]),
                runtimes: Ok(vec![]),
                probe_delay: None,
                hang_probe: false,
            },
        ]
    };
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join("fleet-rollout.json");
    let selected = || {
        vec![
            "cc-01:server".to_owned(),
            "mac-studio:server".to_owned(),
            "local:server".to_owned(),
        ]
    };

    let before = Arc::new(MockFleetBackend::new(machines(OLD)));
    let hub = FleetUpdater::new(Arc::clone(&before) as Arc<dyn FleetBackend>);
    hub.set_rollout_journal(journal.clone());
    let res = hub.apply(selected(), vec![]).await;
    assert_eq!(res.servers[2].status, FleetApplyItemStatus::Updated);
    assert_eq!(res.servers[0].status, FleetApplyItemStatus::Skipped);
    assert_eq!(res.servers[1].status, FleetApplyItemStatus::Skipped);
    assert_eq!(before.trace(), vec!["server:local:server"]);
    let recorded = rollout::load(&journal).unwrap().unwrap();
    assert_eq!(recorded.hub_version, NEW);
    assert_eq!(
        recorded
            .children
            .iter()
            .map(|c| c.id.as_str())
            .collect::<Vec<_>>(),
        ["cc-01:server", "mac-studio:server"]
    );

    // The Hub restarted onto NEW: a new updater on the same data dir finishes the rollout.
    let after = Arc::new(MockFleetBackend::new(machines(NEW)));
    let restarted = FleetUpdater::new(Arc::clone(&after) as Arc<dyn FleetBackend>);
    restarted.set_rollout_journal(journal.clone());
    assert_eq!(restarted.resume_rollout().await, RolloutStep::Finished);
    let mut trace = after.trace();
    trace.sort();
    assert_eq!(
        trace,
        vec!["server:cc-01:server", "server:mac-studio:server"]
    );
    assert!(!journal.exists());
    assert_eq!(restarted.resume_rollout().await, RolloutStep::Nothing);

    // A Hub still on its old version (this process was not replaced yet): its Children wait and the
    // journal stays (C-Gate R1 P1); only its expiry drops it.
    let again =
        FleetUpdater::new(Arc::new(MockFleetBackend::new(machines(OLD))) as Arc<dyn FleetBackend>);
    again.set_rollout_journal(journal.clone());
    let _ = again.apply(selected(), vec![]).await;
    assert!(journal.exists());
    let stuck = Arc::new(MockFleetBackend::new(machines(OLD)));
    let restarted = FleetUpdater::new(Arc::clone(&stuck) as Arc<dyn FleetBackend>);
    restarted.set_rollout_journal(journal.clone());
    assert_eq!(restarted.resume_rollout().await, RolloutStep::Pending);
    assert!(stuck.trace().is_empty());
    assert!(journal.exists());
    let mut expired = rollout::load(&journal).unwrap().unwrap();
    expired.created_ms = 1;
    rollout::save(&journal, &expired).unwrap();
    assert!(matches!(
        restarted.resume_rollout().await,
        RolloutStep::Dropped(_)
    ));
    assert!(stuck.trace().is_empty());
    assert!(!journal.exists());

    // A Child whose apply failed (a timeout, a member's unknown answer) is tried again, and left to a
    // person only after MAX_CHILD_FAILURES failed answers (C-Gate R1 P1).
    let flaky = Arc::new(MockFleetBackend::new(machines(NEW)));
    flaky.set_server_outcome("cc-01:server", Err("member answer unknown".to_owned()));
    rollout::save(
        &journal,
        &Rollout {
            created_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as u64,
            hub_version: NEW.to_owned(),
            forced: false,
            children: vec![RolloutChild {
                id: "cc-01:server".to_owned(),
                done: false,
                detail: None,
                failures: 0,
            }],
        },
    )
    .unwrap();
    let retrying = FleetUpdater::new(Arc::clone(&flaky) as Arc<dyn FleetBackend>);
    retrying.set_rollout_journal(journal.clone());
    for attempt in 1..rollout::MAX_CHILD_FAILURES {
        assert_eq!(
            retrying.resume_rollout().await,
            RolloutStep::Pending,
            "{attempt}"
        );
        let left = rollout::load(&journal).unwrap().unwrap();
        assert_eq!(left.children[0].failures, attempt);
        assert!(!left.children[0].done);
    }
    assert_eq!(retrying.resume_rollout().await, RolloutStep::Finished);
    assert!(!journal.exists());
}

#[test]
fn grok_agent_never_appears_as_cursor_update() {
    for real in [
        "/home/u/.grok/bin/grok",
        "/opt/homebrew/Caskroom/grok-build/1.0.13/grok-1.0.13-macos-aarch64",
    ] {
        let output = format!("CAND\tcursor\tpath\t/home/u/bin/agent\t{real}\t2.0.21\n");
        let facts = runtime_install::parse_probe(&output);
        // Grok's `agent` is skipped during Cursor selection so machines without Cursor Agent
        // omit the Cursor row rather than showing a spurious warning.
        assert!(
            runtime_install::installs(&facts)
                .into_iter()
                .all(|r| r.runtime != "cursor"),
            "Grok-only probe must omit cursor row for {real}"
        );
        // Direct classify() defense-in-depth still marks Grok as OtherProgram, and
        // install_snapshot suppresses current/available versions for any OtherProgram row.
        let cand = facts
            .candidates
            .iter()
            .find(|c| c.runtime == "cursor")
            .unwrap();
        let kind = runtime_install::classify("cursor", cand);
        assert!(matches!(
            kind,
            runtime_install::InstallKind::OtherProgram(_)
        ));
        let install = runtime_install::RuntimeInstall {
            row: "cursor".into(),
            runtime: "cursor".into(),
            command: cand.command.clone(),
            real: cand.real.clone(),
            version_text: cand.version_text.clone(),
            empty_version_exit_zero: false,
            kind,
            shadowed: Vec::new(),
            first_on_path: true,
        };
        let snap = install_snapshot(
            &install,
            Some("2.0.21".into()),
            Ok("2026.12.15-99da7c2".into()),
            true,
            &RoleRead::Standalone,
        );
        let row = build_runtime_entry(&mk_target("local", "local", "local", true, &[]), snap);
        assert_eq!(row.current_version, None);
        assert_eq!(row.available_version, None);
        assert!(!row.update_available);
        assert!(row.reason.as_deref().unwrap().contains("Grok"));
    }
}

#[test]
fn extract_version_text_strips_ansi_escape_codes() {
    assert_eq!(
        extract_version_text("\x1b[32m1.0.2\x1b[0m\n").as_deref(),
        Some("1.0.2")
    );
    assert_eq!(
        extract_version_text("\x1b[1mopencode\x1b[0m \x1b[36mv1.2.3\x1b[0m\n").as_deref(),
        Some("1.2.3")
    );
}

#[test]
fn opencode_empty_exit_zero_surfaces_damaged_or_unsigned_diagnostic() {
    let output = "CAND\topencode\tpath\t/Users/junny/.bun/bin/opencode\t/Users/junny/.bun/install/global/node_modules/opencode-ai/bin/opencode\t\n\
                  BUN\t/Users/junny/.bun/bin/opencode\t/Users/junny/.bun\t/Users/junny/.bun\t/Users/junny/.bun/bin/bun\t../install/global/node_modules/opencode-ai/bin/opencode\topencode-ai\n\
                  VEMPTY\t/Users/junny/.bun/bin/opencode\n";
    let facts = runtime_install::parse_probe(output);
    let install = runtime_install::installs(&facts)
        .into_iter()
        .find(|r| r.runtime == "opencode")
        .unwrap();
    let snap = install_snapshot(
        &install,
        None,
        Ok("1.0.2".into()),
        true,
        &RoleRead::Standalone,
    );
    assert!(!snap.selectable);
    let reason = snap.reason.unwrap();
    assert!(
        reason.contains("empty version output") && reason.contains("damaged or unsigned"),
        "{reason}"
    );
}

#[test]
fn runs_ocx_recognizes_unix_and_windows_npm_cmd_shims() {
    let mk = |cmd: &str| RuntimeInstall {
        row: OPENCODEX_RUNTIME.into(),
        runtime: OPENCODEX_RUNTIME.into(),
        command: cmd.into(),
        real: cmd.into(),
        version_text: "2.100.12".into(),
        empty_version_exit_zero: false,
        kind: runtime_install::InstallKind::OpenCodexDesktop,
        shadowed: Vec::new(),
        first_on_path: true,
    };
    assert!(runs_ocx(&mk("/usr/local/bin/ocx")));
    assert!(runs_ocx(&mk(r"C:\Users\super\.local\bin\ocx.exe")));
    assert!(runs_ocx(&mk(r"C:\Users\super\AppData\Roaming\npm\ocx.cmd")));
    assert!(!runs_ocx(&mk("/Applications/OpenCodex.app")));
}

/// #7237: the cause of a failed runtime update is in the host log too, not only in the dialog's result.
#[tokio::test]
async fn a_failed_runtime_update_is_written_to_the_host_log() {
    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<String>>);
    impl tracing::field::Visit for Log {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            let mut text = self.0.lock().unwrap();
            text.push_str(&format!("{}={value:?} ", field.name()));
        }
    }
    impl tracing::Subscriber for Log {
        fn enabled(&self, meta: &tracing::Metadata<'_>) -> bool {
            *meta.level() <= tracing::Level::WARN
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            event.record(&mut self.clone());
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }
    goat2_host_testkit::keep_tracing_callsites_live();
    let log = Log::default();
    let _guard = tracing::subscriber::set_default(log.clone());
    let entry = FleetRuntimeUpdateEntry {
        id: "local:codex".into(),
        host: "local".into(),
        machine_label: "Local Box".into(),
        runtime: "codex".into(),
        kind: FleetRuntimeKind::ProviderCli,
        open_codex_role: None,
        current_version: Some("1.0.0".into()),
        available_version: Some("1.1.0".into()),
        update_available: true,
        selectable: true,
        reason: None,
        migrate_from: None,
    };
    let backend = MockFleetBackend::new(vec![]);
    backend.set_runtime_outcome(
        "local:codex",
        Err("exited with code 1: npm error code EBUSY".into()),
    );
    let target = mk_target("local", "local", "Local Box", true, &["local"]);
    let result = super::entries::execute_runtime_apply_with_timeout(
        &backend,
        &target,
        &entry,
        Duration::from_secs(10),
    )
    .await;
    assert_eq!(result.status, FleetApplyItemStatus::Failed);
    let text = log.0.lock().unwrap().clone();
    assert!(
        text.contains("codex") && text.contains("npm error code EBUSY"),
        "{text}"
    );
}

#[cfg(unix)]
fn write_executable_script(path: &std::path::Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn grok_probe_reads_latest_version_from_cli_json_and_caches_it() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let grok = home.join(".grok/bin/grok");
    let hits = dir.path().join("hits");
    write_executable_script(
        &grok,
        &format!(
            "#!/bin/sh\n\
             if [ \"$1\" = --version ]; then echo 'grok 2.0.21'; exit 0; fi\n\
             if [ \"$1\" = update ] && [ \"$2\" = --check ] && [ \"$3\" = --json ]; then\n\
               echo hit >> '{}'\n\
               echo '{{\"currentVersion\":\"2.0.21\",\"installedVersion\":\"2.0.21\",\"latestVersion\":\"2.0.25\",\"updateAvailable\":true}}'\n\
               exit 0\n\
             fi\n\
             exit 1\n",
            hits.display()
        ),
    );
    let login_path = format!("{}:/usr/bin:/bin", grok.parent().unwrap().display());
    runtime_install::write_record(
        &data,
        &runtime_install::RuntimeLocations {
            login_path,
            binaries: Vec::new(),
        },
    )
    .unwrap();
    let live = LiveFleetBackend::new("local", "0.0.0", None, Arc::new(Vec::new))
        .with_ssh_config_path(None)
        .with_data_dir(Some(data))
        .with_runtime_home(home)
        .with_runtime_app_dirs(vec![])
        .without_updater_fence();
    let target = mk_target("local", "local", "local", true, &[]);

    let rows = live.probe_runtimes(&target).await.unwrap();
    let row = rows.iter().find(|r| r.runtime == "grok").unwrap();
    assert_eq!(row.current_version.as_deref(), Some("2.0.21"));
    assert_eq!(row.available_version.as_deref(), Some("2.0.25"));
    assert!(row.selectable, "{row:?}");
    assert_eq!(row.reason, None);

    // Second probe hits version_cache and does not re-run `grok update --check --json`.
    let rows2 = live.probe_runtimes(&target).await.unwrap();
    let row2 = rows2.iter().find(|r| r.runtime == "grok").unwrap();
    assert_eq!(row2.available_version.as_deref(), Some("2.0.25"));
    let hit_lines = std::fs::read_to_string(&hits).unwrap().lines().count();
    assert_eq!(hit_lines, 1, "expected cached grok version check");
}

#[cfg(unix)]
#[tokio::test]
async fn legacy_grok_cli_degrades_gracefully_instead_of_saying_no_feed() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let grok = home.join(".grok/bin/grok");
    write_executable_script(
        &grok,
        "#!/bin/sh\n\
         if [ \"$1\" = --version ]; then echo '1.0.5'; exit 0; fi\n\
         echo 'unknown option --check' >&2\n\
         exit 2\n",
    );
    let login_path = format!("{}:/usr/bin:/bin", grok.parent().unwrap().display());
    runtime_install::write_record(
        &data,
        &runtime_install::RuntimeLocations {
            login_path,
            binaries: Vec::new(),
        },
    )
    .unwrap();
    let live = LiveFleetBackend::new("local", "0.0.0", None, Arc::new(Vec::new))
        .with_ssh_config_path(None)
        .with_data_dir(Some(data))
        .with_runtime_home(home)
        .with_runtime_app_dirs(vec![])
        .without_updater_fence();
    let target = mk_target("local", "local", "local", true, &[]);

    let rows = live.probe_runtimes(&target).await.unwrap();
    let row = rows.iter().find(|r| r.runtime == "grok").unwrap();
    assert_eq!(row.current_version.as_deref(), Some("1.0.5"));
    assert_eq!(row.available_version, None);
    assert!(!row.selectable);
    let reason = row.reason.as_deref().unwrap_or("");
    assert_ne!(reason, "latest_version_no_feed");
    assert!(
        reason.contains("grok update --check --json"),
        "expected accurate legacy grok message, got: {reason}"
    );
}

#[test]
fn opencodex_role_reads_embedded_json_runtime_role_and_plain_text_fail_closed() {
    // Embedded JSON after/before non-JSON log lines.
    assert_eq!(
        read_opencodex_role(
            true,
            "(node:99) ExperimentalWarning: feature\n{\"role\":\"child\",\"links\":[]}\n"
        ),
        RoleRead::Role(OpenCodexRole::Child)
    );
    assert_eq!(
        read_opencodex_role(
            true,
            "notice: checking\n{\n  \"schemaVersion\": 1,\n  \"runtimeRole\": \"client\"\n}\ndone\n"
        ),
        RoleRead::Role(OpenCodexRole::Child)
    );
    assert_eq!(
        read_opencodex_role(true, "{\"schemaVersion\":1,\"runtimeRole\":\"standalone\"}"),
        RoleRead::Standalone
    );
    assert_eq!(
        read_opencodex_role(true, "{\"link\":{\"role\":\"none\"}}"),
        RoleRead::Standalone
    );
    // Plain-text ocx status child indicator.
    assert_eq!(
        read_opencodex_role(
            true,
            "Proxy: running (PID 1)\n   Remote Link Home: connected (Home box, lnk_1)\n"
        ),
        RoleRead::Role(OpenCodexRole::Child)
    );
    // Mixed prose containing stray `{}` must stay fail-closed Unknown (never Standalone!).
    assert!(matches!(
        read_opencodex_role(true, "Usage: ocx status\n{}\n"),
        RoleRead::Unknown(_)
    ));
    // Conflicting role fields must fail closed.
    assert!(matches!(
        read_opencodex_role(true, "{\"role\":\"home\",\"runtimeRole\":\"client\"}"),
        RoleRead::Unknown(_)
    ));
    // Error JSON with no role/link keys must fail closed.
    assert!(matches!(
        read_opencodex_role(true, "{\"error\":\"proxy unreachable\"}"),
        RoleRead::Unknown(_)
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn legacy_opencodex_2_5_4_standalone_unblocks_while_linked_stays_child() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let prefix = home.join("npm");
    let pkg = prefix.join("lib/node_modules/@bitkyc08/opencodex");
    std::fs::create_dir_all(pkg.join("bin")).unwrap();
    std::fs::create_dir_all(prefix.join("bin")).unwrap();
    let ocx_entry = pkg.join("bin/ocx.mjs");
    write_executable_script(
        &ocx_entry,
        "#!/bin/sh\n\
         if [ \"$1\" = --version ]; then echo 'opencodex 2.5.4'; exit 0; fi\n\
         if [ \"$1\" = link ]; then echo 'unknown command: link' >&2; exit 1; fi\n\
         if [ \"$1\" = status ]; then echo 'Proxy: stopped'; exit 0; fi\n\
         exit 1\n",
    );
    std::os::unix::fs::symlink(&ocx_entry, prefix.join("bin/ocx")).unwrap();
    write_executable_script(
        &prefix.join("bin/npm"),
        "#!/bin/sh\nif [ \"$1\" = prefix ]; then echo '/other/prefix'; exit 0; fi\nexit 0\n",
    );
    let login_path = format!("{}:/usr/bin:/bin", prefix.join("bin").display());
    runtime_install::write_record(
        &data,
        &runtime_install::RuntimeLocations {
            login_path,
            binaries: Vec::new(),
        },
    )
    .unwrap();

    let live = LiveFleetBackend::new("local", "0.0.0", None, Arc::new(Vec::new))
        .with_ssh_config_path(None)
        .with_data_dir(Some(data))
        .with_runtime_home(home.clone())
        .with_runtime_app_dirs(vec![])
        .without_updater_fence();
    let target = mk_target("local", "local", "local", true, &[]);

    // Clean legacy 2.5.4 with no Remote Link artifacts resolves to Standalone (not blocked by role).
    let rows = live.probe_runtimes(&target).await.unwrap();
    let row = rows
        .iter()
        .find(|r| r.runtime == OPENCODEX_RUNTIME)
        .unwrap();
    assert_eq!(row.open_codex_role, None);
    assert!(
        !row.reason
            .as_deref()
            .unwrap_or("")
            .contains("OpenCodex role"),
        "legacy standalone 2.5.4 should not be blocked by role check: {row:?}"
    );

    // If ~/.opencodex/config.json shows a Child link, it MUST be classified as Child, never Standalone!
    std::fs::create_dir_all(home.join(".opencodex")).unwrap();
    std::fs::write(
        home.join(".opencodex/config.json"),
        r#"{"runtimeRole":"client","client":{"link":{"id":"lnk_1"}}}"#,
    )
    .unwrap();
    let rows_child = live.probe_runtimes(&target).await.unwrap();
    let row_child = rows_child
        .iter()
        .find(|r| r.runtime == OPENCODEX_RUNTIME)
        .unwrap();
    assert_eq!(row_child.open_codex_role, Some(OpenCodexRole::Child));

    // If ~/.opencodex/config.json is corrupt, fail closed (Unknown role).
    std::fs::write(home.join(".opencodex/config.json"), "{broken json").unwrap();
    let rows_corrupt = live.probe_runtimes(&target).await.unwrap();
    let row_corrupt = rows_corrupt
        .iter()
        .find(|r| r.runtime == OPENCODEX_RUNTIME)
        .unwrap();
    assert_eq!(row_corrupt.open_codex_role, None);
    assert!(
        row_corrupt
            .reason
            .as_deref()
            .unwrap_or("")
            .contains("OpenCodex role"),
        "corrupt config must fail closed: {row_corrupt:?}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn broken_omo_shim_surfaces_sanitized_version_read_diagnostic() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let omo = home.join(".local/bin/omo");
    let sample_pat = ["ghp_", "0123456789abcdefghijklmnopqrstuvwxyzAB"].concat();
    write_executable_script(
        &omo,
        &format!(
            "#!/bin/sh\n\
             echo \"omo: runtime target missing at /u/.npm/_npx/pkg/dist/cli/index.js; token Bearer {sample_pat}; reinstall with: npx --yes omo-ai@latest install --no-tui\" >&2\n\
             exit 1\n"
        ),
    );
    let login_path = format!("{}:/usr/bin:/bin", omo.parent().unwrap().display());
    runtime_install::write_record(
        &data,
        &runtime_install::RuntimeLocations {
            login_path,
            binaries: Vec::new(),
        },
    )
    .unwrap();

    let live = LiveFleetBackend::new("local", "0.0.0", None, Arc::new(Vec::new))
        .with_ssh_config_path(None)
        .with_data_dir(Some(data))
        .with_runtime_home(home)
        .with_runtime_app_dirs(vec![])
        .without_updater_fence();
    let target = mk_target("local", "local", "local", true, &[]);

    let rows = live.probe_runtimes(&target).await.unwrap();
    let row = rows.iter().find(|r| r.runtime == "omo").unwrap();
    assert!(!row.selectable);
    assert_eq!(row.current_version, None);
    let reason = row.reason.as_deref().unwrap_or("");
    assert!(
        reason.contains("GOAT could not read the version of")
            && reason.contains("omo: runtime target missing"),
        "expected broken-shim diagnostic in reason, got: {reason}"
    );
    assert!(
        !reason.contains(&sample_pat),
        "diagnostic must redact secrets: {reason}"
    );
}

#[test]
fn grok_update_check_parser_validates_orderable_versions_and_update_available_flag() {
    let parsed = parse_grok_update_check(
        "{\"currentVersion\":\"2.0.21\",\"installedVersion\":\"2.0.21\",\"latestVersion\":\"2.0.25\",\"updateAvailable\":true}",
    )
    .unwrap();
    assert_eq!(parsed.latest_version.as_deref(), Some("2.0.25"));
    assert_eq!(parsed.current_version.as_deref(), Some("2.0.21"));
    assert_eq!(parsed.update_available, Some(true));

    // Embedded JSON with ANSI + prefix log lines.
    let embedded = parse_grok_update_check(
        "\x1b[33mchecking...\x1b[0m\n{\"latestVersion\":\"2.0.26\",\"updateAvailable\":true}\n",
    )
    .unwrap();
    assert_eq!(embedded.latest_version.as_deref(), Some("2.0.26"));

    // Non-orderable version strings must be rejected so they never mark the row up_to_date.
    assert_eq!(
        parse_grok_update_check(r#"{"latestVersion":"unknown"}"#),
        None
    );
    assert_eq!(
        parse_grok_update_check(r#"{"latestVersion":"latest"}"#),
        None
    );
    assert_eq!(parse_grok_update_check("usage: grok update"), None);

    // Explicit `updateAvailable: false` without `latestVersion` still parses as up-to-date.
    let no_update = parse_grok_update_check(r#"{"updateAvailable":false}"#).unwrap();
    assert_eq!(no_update.latest_version, None);
    assert_eq!(no_update.update_available, Some(false));
}

#[cfg(unix)]
#[tokio::test]
async fn grok_update_available_false_reports_up_to_date_and_forget_clears_legacy_miss() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let grok = home.join(".grok/bin/grok");
    let mode = dir.path().join("mode");
    std::fs::write(&mode, "false").unwrap();
    write_executable_script(
        &grok,
        &format!(
            "#!/bin/sh\n\
             if [ \"$1\" = --version ]; then echo 'grok 2.0.21'; exit 0; fi\n\
             m=$(cat '{}')\n\
             if [ \"$m\" = false ]; then\n\
               echo '{{\"latestVersion\":\"2.0.25\",\"updateAvailable\":false}}'\n\
               exit 0\n\
             elif [ \"$m\" = legacy ]; then\n\
               exit 2\n\
             else\n\
               echo '{{\"latestVersion\":\"2.0.25\",\"updateAvailable\":true}}'\n\
               exit 0\n\
             fi\n",
            mode.display()
        ),
    );
    let login_path = format!("{}:/usr/bin:/bin", grok.parent().unwrap().display());
    runtime_install::write_record(
        &data,
        &runtime_install::RuntimeLocations {
            login_path,
            binaries: Vec::new(),
        },
    )
    .unwrap();
    let live = LiveFleetBackend::new("local", "0.0.0", None, Arc::new(Vec::new))
        .with_ssh_config_path(None)
        .with_data_dir(Some(data))
        .with_runtime_home(home)
        .with_runtime_app_dirs(vec![])
        .without_updater_fence();
    let target = mk_target("local", "local", "local", true, &[]);

    // updateAvailable: false with newer latestVersion (staged rollout hold) stays up_to_date.
    let rows = live.probe_runtimes(&target).await.unwrap();
    let row = rows.iter().find(|r| r.runtime == "grok").unwrap();
    assert_eq!(row.available_version.as_deref(), Some("2.0.21"));
    assert!(!row.selectable);
    assert_eq!(row.reason.as_deref(), Some("up_to_date"));

    // Clear cache and simulate a legacy failure, then verify forget_failed_feeds() clears it.
    live.version_cache.lock().unwrap().clear();
    std::fs::write(&mode, "legacy").unwrap();
    let rows_legacy = live.probe_runtimes(&target).await.unwrap();
    let row_legacy = rows_legacy.iter().find(|r| r.runtime == "grok").unwrap();
    assert_eq!(row_legacy.available_version, None);

    std::fs::write(&mode, "ok").unwrap();
    live.forget_failed_feeds();
    let rows_ok = live.probe_runtimes(&target).await.unwrap();
    let row_ok = rows_ok.iter().find(|r| r.runtime == "grok").unwrap();
    assert_eq!(row_ok.available_version.as_deref(), Some("2.0.25"));
    assert!(row_ok.selectable);
}

#[test]
fn opencodex_disk_role_and_structural_rules_fail_closed() {
    // Top-level local proxy listener.state must NOT be misclassified as Home,
    // and empty child object must NOT be misclassified as Child.
    assert_eq!(
        read_opencodex_role(true, r#"{"listener":{"state":"running"},"child":{}}"#),
        RoleRead::Standalone
    );
    // Remote-Link-scoped link.listener.state indicates Home.
    assert_eq!(
        read_opencodex_role(true, r#"{"link":{"listener":{"state":"listening"}}}"#),
        RoleRead::Role(OpenCodexRole::Home)
    );
    // Conflicting plain-text indicators fail closed.
    assert!(matches!(
        read_opencodex_role(
            true,
            "Role: home\nRemote Link Home: connected (Home a, lnk_1)\n"
        ),
        RoleRead::Unknown(_)
    ));

    let clean_disk = DiskOpenCodexState {
        dir_readable: true,
        config: DiskConfigState::Absent,
        child_links: DiskProbeState::Absent,
        home_links: DiskProbeState::Absent,
    };
    // Legacy < 2.50.0 with clean disk -> Standalone; modern >= 2.50.0 -> None (Unknown).
    assert_eq!(
        read_opencodex_role_from_disk(&clean_disk, "opencodex 2.5.4"),
        Some(RoleRead::Standalone)
    );
    assert_eq!(
        read_opencodex_role_from_disk(&clean_disk, "opencodex 2.100.35"),
        None
    );

    // Any Unreadable field short-circuits to None even on legacy 2.5.4.
    for unreadable in [
        DiskOpenCodexState {
            dir_readable: false,
            ..clean_disk.clone()
        },
        DiskOpenCodexState {
            config: DiskConfigState::Unreadable,
            ..clean_disk.clone()
        },
        DiskOpenCodexState {
            child_links: DiskProbeState::Unreadable,
            ..clean_disk.clone()
        },
        DiskOpenCodexState {
            home_links: DiskProbeState::Unreadable,
            ..clean_disk.clone()
        },
    ] {
        assert_eq!(
            read_opencodex_role_from_disk(&unreadable, "2.5.4"),
            None,
            "{unreadable:?}"
        );
    }

    // Contradictory child + home or standalone + child links fail closed.
    let both = DiskOpenCodexState {
        child_links: DiskProbeState::Present,
        home_links: DiskProbeState::Present,
        ..clean_disk.clone()
    };
    assert_eq!(read_opencodex_role_from_disk(&both, "2.5.4"), None);

    let standalone_with_child = DiskOpenCodexState {
        config: DiskConfigState::Parsed(serde_json::json!({"runtimeRole": "standalone"})),
        child_links: DiskProbeState::Present,
        ..clean_disk.clone()
    };
    assert_eq!(
        read_opencodex_role_from_disk(&standalone_with_child, "2.5.4"),
        None
    );

    // Home links without contradictions resolve to Home.
    let home_only = DiskOpenCodexState {
        home_links: DiskProbeState::Present,
        ..clean_disk
    };
    assert_eq!(
        read_opencodex_role_from_disk(&home_only, "2.5.4"),
        Some(RoleRead::Role(OpenCodexRole::Home))
    );
}

#[test]
fn version_read_diagnostic_prefers_actionable_node_error_and_windows_shim_refuses_shell() {
    let node_err = "\x1b[31mnode:internal/modules/cjs/loader:1228\x1b[0m\n\
                    (node:42) ExperimentalWarning: SQLite\n\
                    Error: Cannot find module '/home/u/.npm/_npx/pkg/dist/cli/index.js'\n\
                        at Module._resolveFilename (node:internal/modules/cjs/loader:1225:15)\n";
    let diag = version_read_diagnostic(node_err, "").unwrap();
    assert!(
        diag.starts_with("Error: Cannot find module"),
        "expected Error line over node:internal header, got: {diag}"
    );
    assert!(diag.len() <= MAX_VERSION_DIAGNOSTIC_BYTES);

    // Unresolvable Windows .cmd shim refuses without falling back to cmd.exe.
    let dir = tempfile::tempdir().unwrap();
    let broken_cmd = dir.path().join("omo.cmd");
    std::fs::write(&broken_cmd, "@echo off\r\n\"%dp0%\\missing.js\" %*\r\n").unwrap();
    let live = LiveFleetBackend::new("win", "0.0.0", None, Arc::new(Vec::new))
        .with_windows_runtimes(dir.path().as_os_str().to_os_string(), None);
    let target = mk_target("local", "local", "win", true, &[]);
    let err = live
        .resolve_local_executable(&target, &broken_cmd.to_string_lossy(), None)
        .unwrap_err();
    assert!(err.contains("without invoking a shell"), "{err}");
}

#[test]
fn opencodex_c_gate_r1_regressions_stay_fail_closed() {
    // P1-1: Pretty-printed outer JSON preceded by a warning line must NOT be overwritten by a
    // nested object inside `links: [ { ... } ]`.
    let home_with_child_link = "(node:42) ExperimentalWarning: test\n\
{\n\
  \"role\": \"home\",\n\
  \"links\": [\n\
    {\n\
      \"id\": \"lnk_1\",\n\
      \"role\": \"child\"\n\
    }\n\
  ]\n\
}\n";
    assert_eq!(
        read_opencodex_role(true, home_with_child_link),
        RoleRead::Role(OpenCodexRole::Home)
    );
    let child_with_none_nested = "notice: starting\n\
{\n\
  \"role\": \"child\",\n\
  \"links\": [\n\
    {\n\
      \"id\": \"lnk_old\",\n\
      \"role\": \"none\"\n\
    }\n\
  ]\n\
}\n";
    assert_eq!(
        read_opencodex_role(true, child_with_none_nested),
        RoleRead::Role(OpenCodexRole::Child)
    );

    // P1-2: `schemaVersion` + `error` must still fail closed (not Standalone), and explicit CLI
    // refusals are never eligible for fallback.
    let err_with_schema =
        read_opencodex_role(true, r#"{"schemaVersion":1,"error":"proxy unreachable"}"#);
    assert!(matches!(err_with_schema, RoleRead::Unknown(_)));
    assert!(!is_role_fallback_eligible(&err_with_schema));
    let conflict = read_opencodex_role(true, r#"{"role":"home","runtimeRole":"client"}"#);
    assert!(!is_role_fallback_eligible(&conflict));
    let unknown_role = read_opencodex_role(true, r#"{"role":"relay"}"#);
    assert!(!is_role_fallback_eligible(&unknown_role));
    assert!(is_role_fallback_eligible(&read_opencodex_role(
        false,
        "unknown command"
    )));
    assert!(is_role_fallback_eligible(&read_opencodex_role(
        true,
        "Proxy: stopped"
    )));

    // P1-3: `client.link: null` must not mask `client.serverUrl`, and empty `client.link` values
    // (`{}`, `[]`, `false`) must not falsely trigger Child or conflict with `standalone`.
    assert_eq!(
        read_opencodex_role(
            true,
            r#"{"client":{"link":null,"serverUrl":"https://home.example"}}"#
        ),
        RoleRead::Role(OpenCodexRole::Child)
    );
    for empty_link in ["{}", "[]", "false", "\"\""] {
        assert_eq!(
            read_opencodex_role(
                true,
                &format!(r#"{{"runtimeRole":"standalone","client":{{"link":{empty_link}}}}}"#)
            ),
            RoleRead::Standalone,
            "{empty_link}"
        );
    }

    // P1-4: `hub-state.json` `role` field is inspected fail-closed.
    assert_eq!(
        parse_hub_state_home_links(&serde_json::json!({"role": "home"})),
        DiskProbeState::Present
    );
    assert_eq!(
        parse_hub_state_home_links(&serde_json::json!({"role": "hub"})),
        DiskProbeState::Present
    );
    assert_eq!(
        parse_hub_state_home_links(&serde_json::json!({"role": "child"})),
        DiskProbeState::Unreadable
    );
    assert_eq!(
        parse_hub_state_home_links(&serde_json::json!({"role": "mirror"})),
        DiskProbeState::Unreadable
    );
    assert_eq!(
        parse_hub_state_home_links(&serde_json::json!({"role": "standalone"})),
        DiskProbeState::Absent
    );
    assert_eq!(
        parse_hub_state_home_links(
            &serde_json::json!({"role": "standalone", "links": [{"id": "l1"}]})
        ),
        DiskProbeState::Unreadable
    );
}

#[cfg(unix)]
#[tokio::test]
async fn explicit_cli_role_conflict_never_falls_back_to_status_or_disk() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let prefix = home.join("npm");
    let pkg = prefix.join("lib/node_modules/@bitkyc08/opencodex");
    std::fs::create_dir_all(pkg.join("bin")).unwrap();
    std::fs::create_dir_all(prefix.join("bin")).unwrap();
    let ocx_entry = pkg.join("bin/ocx.mjs");
    // Even on legacy 2.5.4 with clean disk, if `link status --json` explicitly returns a role
    // conflict or unknown role, GOAT must NOT fall through to `status --json` or disk Standalone.
    write_executable_script(
        &ocx_entry,
        "#!/bin/sh\n\
         if [ \"$1\" = --version ]; then echo 'opencodex 2.5.4'; exit 0; fi\n\
         if [ \"$1\" = link ]; then echo '{\"role\":\"home\",\"runtimeRole\":\"client\"}'; exit 0; fi\n\
         if [ \"$1\" = status ]; then echo '{}'; exit 0; fi\n\
         exit 1\n",
    );
    std::os::unix::fs::symlink(&ocx_entry, prefix.join("bin/ocx")).unwrap();
    write_executable_script(
        &prefix.join("bin/npm"),
        "#!/bin/sh\nif [ \"$1\" = prefix ]; then echo '/other/prefix'; exit 0; fi\nexit 0\n",
    );
    let login_path = format!("{}:/usr/bin:/bin", prefix.join("bin").display());
    runtime_install::write_record(
        &data,
        &runtime_install::RuntimeLocations {
            login_path,
            binaries: Vec::new(),
        },
    )
    .unwrap();
    let live = LiveFleetBackend::new("local", "0.0.0", None, Arc::new(Vec::new))
        .with_ssh_config_path(None)
        .with_data_dir(Some(data))
        .with_runtime_home(home)
        .with_runtime_app_dirs(vec![])
        .without_updater_fence();
    let target = mk_target("local", "local", "local", true, &[]);

    let rows = live.probe_runtimes(&target).await.unwrap();
    let row = rows
        .iter()
        .find(|r| r.runtime == OPENCODEX_RUNTIME)
        .unwrap();
    assert!(!row.selectable, "{row:?}");
    assert!(
        row.reason
            .as_deref()
            .unwrap_or("")
            .contains("conflicting roles"),
        "expected fail-closed conflict refusal, got: {row:?}"
    );
}

#[test]
fn ssh_host_alias_validation_rejects_at_sign_option_and_unicode_whitespace() {
    for bad in [
        "",
        "-oProxyCommand=id",
        "@host",
        "user@-opt",
        "user@",
        "a@b@c",
        " prod-box",
        "prod-box ",
        "\u{00a0}prod-box",
        "prod\u{2003}box",
        "prod\u{3000}box",
        ".",
        "..",
        "host%n",
    ] {
        assert!(
            !is_valid_ssh_host_alias(bad),
            "is_valid_ssh_host_alias must reject {bad:?}"
        );
    }
    for good in [
        "prod-box",
        "user@prod-box",
        "10.0.0.1",
        "[::1]",
        "dev.host_1",
    ] {
        assert!(
            is_valid_ssh_host_alias(good),
            "is_valid_ssh_host_alias must accept {good:?}"
        );
    }
}

#[test]
fn fleet_ssh_runtime_command_enforces_probe_floor_host_key_checking_and_env_scrub() {
    let live = LiveFleetBackend::new("local", "0.1.0", None, Arc::new(Vec::new));
    let remote = mk_target("peer", "user@peer-box", "Peer", false, &[]);
    let cmd = live
        .runtime_command(&remote, "echo ok")
        .expect("valid remote ssh target");
    let args: Vec<String> = cmd
        .as_std()
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    for floor_arg in crate::ssh::host_key::PROBE_FLOOR {
        assert!(
            args.iter().any(|a| a == floor_arg),
            "missing PROBE_FLOOR arg {floor_arg:?} in {args:?}"
        );
    }
    for required in [
        "StrictHostKeyChecking=yes",
        "ControlMaster=no",
        "PermitLocalCommand=no",
        "ForwardAgent=no",
        "PasswordAuthentication=no",
        "KbdInteractiveAuthentication=no",
    ] {
        assert!(
            args.iter().any(|a| a == required),
            "missing SSH hardening option {required:?} in {args:?}"
        );
    }
    let envs: Vec<(String, Option<String>)> = cmd
        .as_std()
        .get_envs()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.map(|val| val.to_string_lossy().into_owned()),
            )
        })
        .collect();
    assert!(
        envs.iter()
            .any(|(k, v)| k == "SSH_ASKPASS" && v.as_deref() == Some("")),
        "SSH_ASKPASS must be cleared: {envs:?}"
    );
    assert!(
        envs.iter()
            .any(|(k, v)| k == "SSH_ASKPASS_REQUIRE" && v.as_deref() == Some("never")),
        "SSH_ASKPASS_REQUIRE must be 'never': {envs:?}"
    );

    let bad = mk_target("bad", "user@-opt", "Bad", false, &[]);
    assert!(live.runtime_command(&bad, "echo ok").is_err());
}
