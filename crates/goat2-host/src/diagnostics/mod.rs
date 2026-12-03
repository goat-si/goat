//! Host health, diagnostics, stray process cleanup, structured `host.jsonl` logging,
//! and storage usage/compaction consent guard (CORE-P6-H1).
//!
//! host_log, storage and strays live in `goat2-host-diagnostics` (PART_HOT Wave 1a); this module
//! re-exports them and keeps `HostDiagnostics` here, because its snapshot stamps the facade's
//! `server::version()`.

pub use goat2_host_diagnostics::*;

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{HostAdmission, HostDiskPressure, HostPressure};
use serde::{Deserialize, Serialize};

use crate::stall::StallRecorder;
use crate::util::now_rfc3339;

const STALL_SUMMARY_WINDOW: Duration = Duration::from_secs(5 * 60);

/// Summary of recent runtime stalls for a diagnostics snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StallSummary {
    pub stalled_ms_last_5m: u64,
    pub longest_event_loop_stall_ms_last_5m: u64,
    pub log_path: String,
}

/// Options controlling what [`HostDiagnostics::collect_snapshot`] includes and rescans.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostDiagnosticsOptions {
    pub include_logs: bool,
    pub log_limit: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_log_level: Option<HostLogLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_category: Option<String>,
    pub rescan_strays: bool,
    pub rescan_storage: bool,
}

impl Default for HostDiagnosticsOptions {
    fn default() -> Self {
        Self {
            include_logs: true,
            log_limit: 100,
            min_log_level: None,
            log_category: None,
            rescan_strays: false,
            rescan_storage: false,
        }
    }
}

/// Unified host health and diagnostics snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostDiagnosticsSnapshot {
    pub collected_at: String,
    pub host_pid: u32,
    pub uptime_secs: u64,
    pub server_version: String,
    pub platform: String,
    pub arch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pressure: Option<HostPressure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<HostDiskPressure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admission: Option<HostAdmission>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stalls: Option<StallSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strays: Option<StrayScanReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage: Option<StorageUsageReport>,
    pub host_log: HostLogStats,
    pub recent_logs: Vec<HostLogEntry>,
}

struct Inner {
    started_at: Instant,
    host_log: HostLogWriter,
    strays: StrayProcessMonitor,
    storage: StorageConsentGuard,
}

/// Unified host diagnostics service bundling structured logs, stray monitoring, and storage guard.
#[derive(Clone)]
pub struct HostDiagnostics {
    inner: Arc<Inner>,
}

impl HostDiagnostics {
    /// Open host diagnostics rooted at `data_dir` for `environment_id`.
    pub fn open(data_dir: PathBuf, environment_id: String) -> io::Result<Self> {
        let host_log = HostLogWriter::shared_or_open(&data_dir)?;
        let strays = StrayProcessMonitor::new(data_dir.clone());
        let storage = StorageConsentGuard::new(data_dir, environment_id);
        Ok(Self::with_components(host_log, strays, storage))
    }

    /// Construct a diagnostics service from explicit components (useful for tests).
    pub fn with_components(
        host_log: HostLogWriter,
        strays: StrayProcessMonitor,
        storage: StorageConsentGuard,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                started_at: Instant::now(),
                host_log,
                strays,
                storage,
            }),
        }
    }

    pub fn host_log(&self) -> &HostLogWriter {
        &self.inner.host_log
    }

    pub fn strays(&self) -> &StrayProcessMonitor {
        &self.inner.strays
    }

    pub fn storage(&self) -> &StorageConsentGuard {
        &self.inner.storage
    }

    pub fn uptime_secs(&self) -> u64 {
        self.inner.started_at.elapsed().as_secs()
    }

    /// Run stray process detection and cleanup on Tokio's blocking pool, recording structured
    /// audit entries in `host.jsonl`.
    pub async fn run_stray_cleanup(&self, dry_run: bool) -> StrayCleanupResult {
        let monitor = self.inner.strays.clone();
        let host_log = self.inner.host_log.clone();
        tokio::task::spawn_blocking(move || monitor.cleanup(dry_run, Some(&host_log)))
            .await
            .unwrap_or_else(|_| StrayCleanupResult {
                cleaned_at: now_rfc3339(),
                dry_run,
                attempted: 0,
                stopped: 0,
                skipped: 0,
                failed: 0,
                entries: Vec::new(),
            })
    }

    /// Collect a complete host diagnostics snapshot, offloading any requested disk/process rescans
    /// onto Tokio's blocking pool so the async runtime is never blocked.
    pub async fn collect_snapshot(
        &self,
        opts: HostDiagnosticsOptions,
        pressure: Option<HostPressure>,
        disk: Option<HostDiskPressure>,
        admission: Option<HostAdmission>,
        stalls: Option<&StallRecorder>,
    ) -> HostDiagnosticsSnapshot {
        let strays_fut = async {
            if opts.rescan_strays {
                let monitor = self.inner.strays.clone();
                tokio::task::spawn_blocking(move || monitor.scan())
                    .await
                    .ok()
            } else {
                self.inner.strays.latest()
            }
        };

        let storage_fut = async {
            if opts.rescan_storage {
                let guard = self.inner.storage.clone();
                tokio::task::spawn_blocking(move || guard.scan()).await.ok()
            } else {
                self.inner.storage.latest_report()
            }
        };

        let (strays, storage) = tokio::join!(strays_fut, storage_fut);

        let stall_summary = stalls.map(|recorder| {
            let since = Instant::now()
                .checked_sub(STALL_SUMMARY_WINDOW)
                .unwrap_or(self.inner.started_at);
            StallSummary {
                stalled_ms_last_5m: recorder.stalled_ms_since(since),
                longest_event_loop_stall_ms_last_5m: recorder
                    .longest_event_loop_stall_ms_since(since),
                log_path: recorder.path().display().to_string(),
            }
        });

        let host_log_stats = self.inner.host_log.stats();
        let recent_logs = if opts.include_logs {
            self.inner.host_log.recent(
                opts.log_limit,
                opts.min_log_level,
                opts.log_category.as_deref(),
            )
        } else {
            Vec::new()
        };

        HostDiagnosticsSnapshot {
            collected_at: now_rfc3339(),
            host_pid: std::process::id(),
            uptime_secs: self.uptime_secs(),
            server_version: crate::server::version(),
            platform: std::env::consts::OS.to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
            pressure,
            disk,
            admission,
            stalls: stall_summary,
            strays,
            storage,
            host_log: host_log_stats,
            recent_logs,
        }
    }
}

// Tests that need the facade: `HostDiagnostics` (kept here) or a whole `Host`.
#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;
    use std::time::Duration;

    use goat2_contracts::{
        HostAdmission, HostDiskPressure, HostPressure, HostPressureLevel, HostPressureReason,
        HostPressureReasonLevel, HostPressureSignal,
    };
    use goat2_host_diagnostics::test_support::{FakeBehavior, MockInspector, seed_data_dir};
    use serde_json::{Value, json};

    use super::*;
    use crate::stall::StallRecorder;
    use crate::util::now_rfc3339;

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

    #[tokio::test]
    async fn host_storage_consent_ticket_survives_restart_across_host_generations() {
        let dir = tempfile::tempdir().unwrap();
        seed_data_dir(dir.path());

        // Generation 1: open host, scan storage, issue and approve a consent ticket.
        let store1: Arc<dyn crate::store::ThreadStore> =
            Arc::new(crate::store::LaneAStore::open(dir.path()).unwrap().0);
        let opts1 = crate::core::HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "secret".into(),
            dir.path().display().to_string(),
        );
        let host1 = crate::core::Host::open_with_factories(
            opts1,
            store1,
            std::collections::BTreeMap::new(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let guard1 = host1
            .diagnostics()
            .expect("host1 diagnostics must initialize")
            .storage()
            .clone();
        let report1 = guard1.scan();
        let rotated = report1
            .items
            .iter()
            .find(|i| i.id == "rotated_logs:logs/host.jsonl.1")
            .expect("seeded rotated log must be found")
            .clone();
        let selection = vec![StorageCleanSelection {
            id: rotated.id.clone(),
            token: rotated.token.clone(),
        }];
        let ticket =
            match guard1.request_or_execute(false, Some(selection.clone()), None, "agent", None) {
                StorageCompactionOutcome::NeedsConsent { ticket } => ticket,
                other => panic!("expected NeedsConsent, got {other:?}"),
            };
        assert!(
            !ticket.environment_id.starts_with("local-gen-"),
            "diagnostics environment_id must be persistent, not generation-ephemeral: {}",
            ticket.environment_id
        );
        let persisted_env_id = goat2_fleet::identity::device_id(dir.path(), || {
            panic!("environment-id must already exist")
        })
        .unwrap();
        assert_eq!(ticket.environment_id, persisted_env_id);
        guard1.approve_ticket(&ticket.approval_id).unwrap();

        // Shutdown & drop generation 1.
        drop(guard1);
        host1.shutdown().await;
        drop(host1);

        // Generation 2: reopen host on the same data_dir with a different host_generation.
        let store2: Arc<dyn crate::store::ThreadStore> =
            Arc::new(crate::store::LaneAStore::open(dir.path()).unwrap().0);
        let opts2 = crate::core::HostOptions::new(
            dir.path().to_path_buf(),
            2,
            "secret".into(),
            dir.path().display().to_string(),
        );
        let host2 = crate::core::Host::open_with_factories(
            opts2,
            store2,
            std::collections::BTreeMap::new(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let guard2 = host2
            .diagnostics()
            .expect("host2 diagnostics must initialize")
            .storage()
            .clone();

        // Persisted approved ticket from generation 1 must validate and execute in generation 2.
        let outcome = guard2.request_or_execute(
            false,
            Some(selection),
            Some(&ticket.approval_id),
            "agent",
            None,
        );
        assert!(
            matches!(outcome, StorageCompactionOutcome::Executed { .. }),
            "persisted ticket must succeed after host restart across generations, got: {outcome:?}"
        );
        assert!(
            !dir.path().join("logs/host.jsonl.1").exists(),
            "approved rotated log should be deleted after execution"
        );

        drop(guard2);
        host2.shutdown().await;
    }
}
