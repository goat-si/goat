use std::fs;
use std::sync::Arc;
use std::time::Duration;

use crate::test_support::{FakeBehavior, MockInspector, seed_data_dir};
use goat2_contracts::{
    HostAdmission, HostDiskPressure, HostPressure, HostPressureLevel, HostPressureReason,
    HostPressureReasonLevel, HostPressureSignal,
};
use serde_json::{Value, json};

use super::*;
use crate::stall::StallRecorder;
use crate::util::now_rfc3339;
use crate::*;

#[tokio::test]
async fn collect_snapshot_aggregates_all_diagnostics_and_rescans_via_blocking_pool() {
    let dir = tempfile::tempdir().unwrap();
    seed_data_dir(dir.path());

    let host_log = HostLogWriter::open(dir.path()).unwrap();
    host_log.record(HostLogLevel::Info, "boot", "host started", None);
    host_log.record(
        HostLogLevel::Warn,
        "health",
        "elevated pressure detected",
        Some(json!({ "signal": "load" })),
    );

    let inspector = Arc::new(MockInspector::new(501, Vec::new()));
    let strays = StrayProcessMonitor::with_inspector(
        dir.path().to_path_buf(),
        inspector,
        std::process::id(),
        Duration::from_millis(20),
        Duration::from_millis(5),
    );
    let storage = StorageConsentGuard::new(dir.path().to_path_buf(), "env-snap".to_owned());
    let diagnostics = HostDiagnostics::with_components(host_log, strays, storage);

    let stall_recorder = StallRecorder::open(dir.path()).unwrap();
    stall_recorder.record("event_loop", 240, json!({}));
    stall_recorder.record("actor", 120, json!({}));

    let pressure = HostPressure {
        level: HostPressureLevel::Elevated,
        hard_hold: None,
        since: now_rfc3339(),
        reasons: vec![HostPressureReason {
            signal: HostPressureSignal::Load,
            level: HostPressureReasonLevel::Elevated,
            message: "load above threshold".to_owned(),
        }],
        load_per_core: Some(1.75),
        event_loop_delay_ms: Some(240),
    };
    let disk = HostDiskPressure {
        level: HostPressureLevel::Ok,
        since: now_rfc3339(),
        available_bytes: 100_000_000_000,
        total_bytes: 500_000_000_000,
    };
    let admission = HostAdmission {
        running: 2,
        waiting: 0,
        waiting_thread_ids: Vec::new(),
        max_runs: None,
    };

    // First snapshot without rescanning: strays & storage are None (no cached scans yet).
    let cached_snap = diagnostics
        .collect_snapshot(
            HostDiagnosticsOptions {
                include_logs: false,
                ..HostDiagnosticsOptions::default()
            },
            Some(pressure.clone()),
            Some(disk.clone()),
            Some(admission.clone()),
            Some(&stall_recorder),
        )
        .await;
    assert!(cached_snap.strays.is_none());
    assert!(cached_snap.storage.is_none());
    assert!(cached_snap.recent_logs.is_empty());
    assert_eq!(cached_snap.host_log.ring_len, 2);
    let stalls = cached_snap.stalls.as_ref().unwrap();
    assert_eq!(stalls.stalled_ms_last_5m, 360);
    assert_eq!(stalls.longest_event_loop_stall_ms_last_5m, 240);

    // Second snapshot with rescans enabled and log filter.
    let full_snap = diagnostics
        .collect_snapshot(
            HostDiagnosticsOptions {
                include_logs: true,
                log_limit: 50,
                min_log_level: Some(HostLogLevel::Warn),
                log_category: Some("health".to_owned()),
                rescan_strays: true,
                rescan_storage: true,
                probe_wsl: true,
            },
            Some(pressure),
            Some(disk),
            Some(admission),
            Some(&stall_recorder),
        )
        .await;

    assert!(full_snap.strays.is_some());
    assert!(full_snap.storage.is_some());
    assert_eq!(full_snap.recent_logs.len(), 1);
    assert_eq!(full_snap.recent_logs[0].category, "health");

    // Verify camelCase JSON structure.
    let json_val: Value = serde_json::to_value(&full_snap).unwrap();
    assert!(json_val.get("collectedAt").is_some());
    assert!(json_val.get("hostPid").is_some());
    assert!(json_val.get("uptimeSecs").is_some());
    assert!(json_val.get("serverVersion").is_some());
    assert!(json_val.get("hostLog").is_some());
    assert!(json_val.get("recentLogs").is_some());
    assert!(json_val["stalls"].get("stalledMsLast5m").is_some());
    assert!(
        json_val["stalls"]
            .get("longestEventLoopStallMsLast5m")
            .is_some()
    );
}

#[tokio::test]
async fn stray_monitor_detects_non_init_strays_and_protects_active_goat_processes() {
    let root = tempfile::tempdir().unwrap();
    let self_data_dir = root.path().join("self-home");
    fs::create_dir_all(&self_data_dir).unwrap();

    let fake_tmp_root = root.path().join("fake-tmp");
    fs::create_dir_all(&fake_tmp_root).unwrap();
    let old_temp_home = fake_tmp_root.join("old-temp");
    fs::create_dir_all(&old_temp_home).unwrap();
    let live_real_home = root.path().join("live-real-home");
    fs::create_dir_all(&live_real_home).unwrap();

    let missing_systemd = root.path().join("missing-systemd");
    let missing_dead_parent = root.path().join("missing-dead-parent");
    let missing_shell_old = root.path().join("missing-shell-old");
    let missing_shell_fresh = root.path().join("missing-shell-fresh");
    let missing_self_child = root.path().join("missing-self-child");
    let missing_other_goat_child = root.path().join("missing-other-goat-child");

    let now_ms = 2_000_000_000_000i64;
    let old_ms = now_ms - (STRAY_TEMPORARY_HOME_MIN_AGE_MS as i64) - 5_000;
    let fresh_ms = now_ms - 5_000;

    let self_pid = 900u32;
    let rows = vec![
        // Systemd user subreaper (non-PID-1!)
        (
            ProcessRow {
                pid: 50,
                ppid: 1,
                uid: 501,
                started_at_ms: old_ms,
                command: "/lib/systemd/systemd --user".to_owned(),
            },
            FakeBehavior::IgnoreTerm,
        ),
        // Active parent shell
        (
            ProcessRow {
                pid: 60,
                ppid: 50,
                uid: 501,
                started_at_ms: old_ms,
                command: "/bin/zsh -l".to_owned(),
            },
            FakeBehavior::IgnoreTerm,
        ),
        // Active ancestor of self
        (
            ProcessRow {
                pid: 800,
                ppid: 50,
                uid: 501,
                started_at_ms: old_ms,
                command: "/Applications/GOAT.app/Contents/MacOS/electron".to_owned(),
            },
            FakeBehavior::IgnoreTerm,
        ),
        // Self host process
        (
            ProcessRow {
                pid: self_pid,
                ppid: 800,
                uid: 501,
                started_at_ms: old_ms,
                command: format!("goat2-host serve --data-dir {}", self_data_dir.display()),
            },
            FakeBehavior::IgnoreTerm,
        ),
        // Another live GOAT host with a real home
        (
            ProcessRow {
                pid: 700,
                ppid: 50,
                uid: 501,
                started_at_ms: old_ms,
                command: format!("goat2-host serve --data-dir {}", live_real_home.display()),
            },
            FakeBehavior::IgnoreTerm,
        ),
        // STRAY 1: reparented to `systemd --user` (ppid 50 != 1) with deleted home
        (
            ProcessRow {
                pid: 301,
                ppid: 50,
                uid: 501,
                started_at_ms: fresh_ms,
                command: format!("goat2-host serve --data-dir {}", missing_systemd.display()),
            },
            FakeBehavior::ExitOnTerm,
        ),
        // STRAY 2: reparented to `systemd --user` (ppid 50 != 1) with aged temp home
        (
            ProcessRow {
                pid: 302,
                ppid: 50,
                uid: 501,
                started_at_ms: old_ms,
                command: format!("goat2-host serve --data-dir {}", old_temp_home.display()),
            },
            FakeBehavior::ExitOnTerm,
        ),
        // STRAY 3: dead/missing parent (ppid 9999 not in table) with deleted home
        (
            ProcessRow {
                pid: 303,
                ppid: 9999,
                uid: 501,
                started_at_ms: fresh_ms,
                command: format!(
                    "goat2-host serve --data-dir {}",
                    missing_dead_parent.display()
                ),
            },
            FakeBehavior::ExitOnTerm,
        ),
        // PROTECTED 0: server whose launcher shell is still alive (even if old or missing home)
        // must NEVER be classified as a stray or killed.
        (
            ProcessRow {
                pid: 304,
                ppid: 60,
                uid: 501,
                started_at_ms: old_ms,
                command: format!(
                    "goat2-host serve --data-dir {}",
                    missing_shell_old.display()
                ),
            },
            FakeBehavior::IgnoreTerm,
        ),
        // PROTECTED 1: freshly started under shell (age < 60s -> startup race protection)
        (
            ProcessRow {
                pid: 401,
                ppid: 60,
                uid: 501,
                started_at_ms: fresh_ms,
                command: format!(
                    "goat2-host serve --data-dir {}",
                    missing_shell_fresh.display()
                ),
            },
            FakeBehavior::IgnoreTerm,
        ),
        // PROTECTED 2: descendant of self_pid (even with missing dir)
        (
            ProcessRow {
                pid: 402,
                ppid: self_pid,
                uid: 501,
                started_at_ms: old_ms,
                command: format!(
                    "goat2-host serve --data-dir {}",
                    missing_self_child.display()
                ),
            },
            FakeBehavior::IgnoreTerm,
        ),
        // PROTECTED 3: child of another active live GOAT host
        (
            ProcessRow {
                pid: 403,
                ppid: 700,
                uid: 501,
                started_at_ms: old_ms,
                command: format!(
                    "goat2-host serve --data-dir {}",
                    missing_other_goat_child.display()
                ),
            },
            FakeBehavior::IgnoreTerm,
        ),
        // PROTECTED 4: unrelated process under systemd --user
        (
            ProcessRow {
                pid: 404,
                ppid: 50,
                uid: 501,
                started_at_ms: old_ms,
                command: "/usr/bin/python3 -m http.server 8000".to_owned(),
            },
            FakeBehavior::IgnoreTerm,
        ),
    ];

    let inspector = Arc::new(MockInspector::new(501, rows));
    let monitor = StrayProcessMonitor::with_inspector_and_clock(
        self_data_dir.clone(),
        inspector.clone(),
        self_pid,
        Duration::from_millis(30),
        Duration::from_millis(5),
        Arc::new(move || now_ms),
        Some(vec![fake_tmp_root]),
    );
    let host_log = HostLogWriter::open(&self_data_dir).unwrap();
    let storage = StorageConsentGuard::new(self_data_dir.clone(), "env-stray".to_owned());
    let diag = HostDiagnostics::with_components(host_log, monitor, storage);

    let report = diag.strays().scan();
    let detected_pids: Vec<u32> = report.strays.iter().map(|s| s.pid).collect();
    assert_eq!(detected_pids, vec![302, 301, 303], "{report:?}");

    let cleanup = diag.run_stray_cleanup(false).await;
    assert_eq!(cleanup.attempted, 3, "{cleanup:?}");
    assert_eq!(cleanup.stopped, 3, "{cleanup:?}");
    assert_eq!(cleanup.failed, 0, "{cleanup:?}");

    let termed = inspector.term_calls();
    for pid in [301, 302, 303] {
        assert!(termed.contains(&pid), "expected stray {pid} to be signaled");
    }
    for protected in [50, 60, 304, 700, 800, self_pid, 401, 402, 403, 404] {
        assert!(
            !termed.contains(&protected),
            "protected process {protected} must NEVER be signaled"
        );
    }
}

/// Coordinator rule (goat2_win_store_identity): a data folder on a volume the thread store
/// cannot trust is reported once at start (one host log error) and shown in every snapshot.
#[tokio::test]
async fn a_data_dir_volume_problem_is_logged_once_and_shown_in_every_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let diagnostics = HostDiagnostics::open(dir.path().to_path_buf(), "env".into()).unwrap();
    let snap = diagnostics
        .collect_snapshot(HostDiagnosticsOptions::default(), None, None, None, None)
        .await;
    assert!(snap.data_dir_volume.is_none());
    // PERF-P1-07: every snapshot says whether agents get memory limits here.
    let limit = snap
        .agent_memory_limit
        .as_ref()
        .expect("agent memory limit status");
    if cfg!(target_os = "linux") {
        assert!(
            ["available", "disabled", "unavailable"].contains(&limit.state.as_str()),
            "{limit:?}"
        );
        assert_eq!(
            limit.reason.is_none(),
            limit.state == "available",
            "{limit:?}"
        );
    } else {
        assert_eq!(limit.state, "unsupported");
    }
    assert_eq!(
        serde_json::to_value(&snap).unwrap()["agentMemoryLimit"]["state"],
        serde_json::json!(limit.state)
    );
    assert!(
        serde_json::to_value(&snap)
            .unwrap()
            .get("dataDirVolume")
            .is_none()
    );
    let problem = DataDirVolumeProblem {
        kind: "an exFAT volume".into(),
        message: "move the data folder to an NTFS or ReFS drive".into(),
    };
    diagnostics.report_data_dir_volume(problem.clone());
    diagnostics.report_data_dir_volume(problem.clone());
    let snap = diagnostics
        .collect_snapshot(HostDiagnosticsOptions::default(), None, None, None, None)
        .await;
    assert_eq!(snap.data_dir_volume.as_ref(), Some(&problem));
    let logged: Vec<_> = snap
        .recent_logs
        .iter()
        .filter(|e| e.category == "data_dir_volume")
        .collect();
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert_eq!(logged[0].level, HostLogLevel::Error);
    assert!(logged[0].message.contains("an exFAT volume"));
    let value = serde_json::to_value(&snap).unwrap();
    assert_eq!(value["dataDirVolume"]["kind"], "an exFAT volume");
}

#[tokio::test]
async fn a_pen_node_problem_is_logged_once_shown_and_cleared() {
    let dir = tempfile::tempdir().unwrap();
    seed_data_dir(dir.path());
    let diagnostics = HostDiagnostics::open(dir.path().to_path_buf(), "env".into()).unwrap();
    let problem = PenNodeProblem {
        kind: "no_service_dial".into(),
        running_version: None,
        bundled_version: "pen 0.1.0-nightly.20261207.5".into(),
        action: "restarting it onto the bundled goat2-pen".into(),
    };
    diagnostics.report_pen_node(Some(problem.clone()));
    diagnostics.report_pen_node(Some(problem.clone()));
    let snap = diagnostics
        .collect_snapshot(HostDiagnosticsOptions::default(), None, None, None, None)
        .await;
    assert_eq!(snap.pen_node.as_ref(), Some(&problem));
    let logged = snap
        .recent_logs
        .iter()
        .filter(|e| e.category == "pen_node")
        .count();
    assert_eq!(logged, 1);
    assert_eq!(
        serde_json::to_value(&snap).unwrap()["penNode"]["kind"],
        "no_service_dial"
    );
    diagnostics.report_pen_node(None);
    let snap = diagnostics
        .collect_snapshot(HostDiagnosticsOptions::default(), None, None, None, None)
        .await;
    assert!(snap.pen_node.is_none());
}

#[tokio::test]
async fn the_pen_impl_report_is_absent_by_default_logged_once_and_shown() {
    assert_eq!(PenImplReport::of("go", None, None, None), None);
    let dir = tempfile::tempdir().unwrap();
    seed_data_dir(dir.path());
    let diagnostics = HostDiagnostics::open(dir.path().to_path_buf(), "env".into()).unwrap();
    diagnostics.report_pen_impl(PenImplReport::of("go", None, None, None));
    let snap = diagnostics
        .collect_snapshot(HostDiagnosticsOptions::default(), None, None, None, None)
        .await;
    assert!(snap.pen_impl.is_none());
    assert!(
        serde_json::to_value(&snap)
            .unwrap()
            .get("penImpl")
            .is_none()
    );

    let missing = PenImplReport::of(
        "rust",
        None,
        None,
        Some("pen impl rust requested, goat2-pen-rust not found".into()),
    );
    diagnostics.report_pen_impl(missing.clone());
    diagnostics.report_pen_impl(missing.clone());
    let snap = diagnostics
        .collect_snapshot(HostDiagnosticsOptions::default(), None, None, None, None)
        .await;
    assert_eq!(snap.pen_impl, missing);
    let logged: Vec<_> = snap
        .recent_logs
        .iter()
        .filter(|e| e.category == "pen_impl")
        .collect();
    assert_eq!(logged.len(), 1);
    assert_eq!(
        logged[0].message,
        "pen impl rust requested, goat2-pen-rust not found"
    );
    let value = serde_json::to_value(&snap).unwrap();
    assert_eq!(value["penImpl"]["selected"], "rust");
    assert_eq!(
        value["penImpl"]["problem"],
        "pen impl rust requested, goat2-pen-rust not found"
    );

    let ignored = PenImplReport::of(
        "go",
        Some("Rust"),
        Some(std::path::Path::new("/b/goat2-pen")),
        None,
    );
    diagnostics.report_pen_impl(ignored.clone());
    let snap = diagnostics
        .collect_snapshot(HostDiagnosticsOptions::default(), None, None, None, None)
        .await;
    assert_eq!(snap.pen_impl, ignored);
    assert!(snap.recent_logs.iter().any(|e| e.category == "pen_impl"
        && e.message
            == "GOAT_PEN_IMPL=\"Rust\" is neither go nor rust; the host runs Go goat2-pen"));
}

/// The report reads one from an older host, writes the newer fields by their wire names, and leaves
/// out what is unknown.
#[test]
fn the_agent_memory_limit_report_is_additive() {
    use goat2_engine_api::agent_memory_limit::{LimitState, LimitStatus};
    let old = json!({"state": "available", "memoryMax": "80%", "confined": 3, "fellBack": 0});
    let report: AgentMemoryLimitReport = serde_json::from_value(old).unwrap();
    assert_eq!(report.oom_policy, None);
    assert_eq!(report.tool_memory_max, None);
    assert_eq!(report.tool_scopes_confined, 0);
    let value = serde_json::to_value(&report).unwrap();
    assert!(value.get("oomPolicy").is_none() && value.get("toolMemoryMax").is_none());
    assert_eq!(value["toolScopesConfined"], 0);

    let report = AgentMemoryLimitReport::from(LimitStatus {
        state: LimitState::Available,
        memory_max: Some("80%".into()),
        memory_high: Some("70%".into()),
        oom_policy: Some("continue".into()),
        tool_memory_max: Some("60%".into()),
        bound_to: None,
        reason: None,
        confined: 5,
        tool_scopes_confined: 2,
        partial: 0,
        fell_back: 0,
        last_fallback: None,
    });
    let value = serde_json::to_value(&report).unwrap();
    assert_eq!(value["oomPolicy"], "continue");
    assert_eq!(value["toolMemoryMax"], "60%");
    assert_eq!(value["toolScopesConfined"], 2);
    let read: AgentMemoryLimitReport = serde_json::from_value(value).unwrap();
    assert_eq!(read, report);
}
