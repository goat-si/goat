use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{TimeZone, Utc};
use goat2_contracts::{
    HostAdmission, HostDiskPressure, HostPressure, HostPressureLevel, HostPressureReason,
    HostPressureReasonLevel, HostPressureSignal,
};
use serde_json::{Value, json};

use super::*;
use crate::stall::StallRecorder;
use crate::util::{now_rfc3339, older_log};

// ---------------------------------------------------------------------------
// host_log tests
// ---------------------------------------------------------------------------

#[test]
fn host_log_redacts_secrets_in_message_and_nested_fields() {
    let dir = tempfile::tempdir().unwrap();
    let writer = HostLogWriter::open(dir.path()).unwrap();

    let fake_sk = "sk-proj-ABCDEFGHIJKLMNOP1234567890";
    let fake_bearer = "Bearer super-secret-token-value-9999";
    let fake_pw = "my-top-secret-password-42";

    writer.record(
        HostLogLevel::Warn,
        "auth",
        format!("upstream failed with key={fake_sk} and {fake_bearer}"),
        Some(json!({
            "nested": {
                "apiKey": fake_sk,
                "password": fake_pw,
                "note": format!("Authorization: {fake_bearer}"),
                "items": [format!("token={fake_sk}"), "safe-value"]
            },
            "count": 3
        })),
    );

    let recent = writer.recent(10, None, None);
    assert_eq!(recent.len(), 1);
    let entry = &recent[0];
    assert_eq!(entry.level, HostLogLevel::Warn);
    assert_eq!(entry.category, "auth");
    assert!(!entry.message.contains(fake_sk), "{}", entry.message);
    assert!(
        !entry.message.contains("super-secret-token-value-9999"),
        "{}",
        entry.message
    );

    let fields_json = serde_json::to_string(&entry.fields).unwrap();
    assert!(!fields_json.contains(fake_sk), "{fields_json}");
    assert!(!fields_json.contains(fake_pw), "{fields_json}");
    assert!(
        !fields_json.contains("super-secret-token-value-9999"),
        "{fields_json}"
    );
    assert!(fields_json.contains("safe-value"), "{fields_json}");

    // Verify the on-disk host.jsonl file is also fully redacted and valid JSONL.
    let on_disk = fs::read_to_string(writer.path()).unwrap();
    assert!(!on_disk.contains(fake_sk), "{on_disk}");
    assert!(!on_disk.contains(fake_pw), "{on_disk}");
    assert!(
        !on_disk.contains("super-secret-token-value-9999"),
        "{on_disk}"
    );
    let parsed: HostLogEntry = serde_json::from_str(on_disk.lines().next().unwrap()).unwrap();
    assert_eq!(parsed, *entry);
}

#[test]
fn host_log_ring_eviction_and_filtering_preserve_chronological_order() {
    let dir = tempfile::tempdir().unwrap();
    let writer = HostLogWriter::open_capped(dir.path(), HOST_LOG_MAX_BYTES, 4).unwrap();

    writer.record(HostLogLevel::Debug, "net", "m0", None);
    writer.record(HostLogLevel::Info, "net", "m1", None);
    writer.record(HostLogLevel::Warn, "disk", "m2", None);
    writer.record(HostLogLevel::Error, "net", "m3", None);
    writer.record(HostLogLevel::Warn, "net", "m4", None);

    // Ring capacity is 4, so m0 was evicted; remaining are m1, m2, m3, m4.
    let all = writer.recent(10, None, None);
    let msgs: Vec<&str> = all.iter().map(|e| e.message.as_str()).collect();
    assert_eq!(msgs, vec!["m1", "m2", "m3", "m4"]);

    // Limit returns the newest tail in chronological oldest-to-newest order.
    let tail = writer.recent(2, None, None);
    let tail_msgs: Vec<&str> = tail.iter().map(|e| e.message.as_str()).collect();
    assert_eq!(tail_msgs, vec!["m3", "m4"]);

    // Filter by min_level.
    let warns = writer.recent(10, Some(HostLogLevel::Warn), None);
    let warn_msgs: Vec<&str> = warns.iter().map(|e| e.message.as_str()).collect();
    assert_eq!(warn_msgs, vec!["m2", "m3", "m4"]);

    // Filter by min_level + category.
    let net_warns = writer.recent(10, Some(HostLogLevel::Warn), Some("net"));
    let net_warn_msgs: Vec<&str> = net_warns.iter().map(|e| e.message.as_str()).collect();
    assert_eq!(net_warn_msgs, vec!["m3", "m4"]);

    assert!(writer.recent(0, None, None).is_empty());

    let stats = writer.stats();
    assert_eq!(stats.ring_len, 4);
    assert_eq!(stats.ring_capacity, 4);
    assert_eq!(stats.total_written, 5);
    assert_eq!(stats.dropped_on_error, 0);
}

#[test]
fn host_log_rotates_under_cap_and_counts_dropped_on_error() {
    assert_eq!(HOST_LOG_MAX_BYTES, 20 * 1024 * 1024);
    assert_eq!(HOST_LOG_MAX_FILES, 6);

    let dir = tempfile::tempdir().unwrap();
    let writer = HostLogWriter::open_capped(dir.path(), 600, 32).unwrap();
    assert_eq!(writer.max_bytes(), 600);
    assert_eq!(writer.max_files(), HOST_LOG_MAX_FILES);

    for i in 0..40 {
        writer.record(
            HostLogLevel::Info,
            "rot",
            format!("event-number-{i:03}"),
            Some(json!({ "seq": i })),
        );
    }

    let stats = writer.stats();
    let max_archives = (HOST_LOG_MAX_FILES - 1) as u64;
    assert!(stats.current_file_bytes <= 600, "{stats:?}");
    assert!(stats.rotated_file_bytes > 0, "{stats:?}");
    assert!(stats.rotated_file_bytes <= max_archives * 600, "{stats:?}");
    assert_eq!(stats.total_written, 40);
    assert_eq!(stats.dropped_on_error, 0);
    assert!(older_log(writer.path()).exists());
    for idx in 1..=5 {
        let archive = rotated_log_path(writer.path(), idx);
        assert!(archive.exists(), "expected rotated archive {archive:?}");
        assert!(fs::metadata(&archive).unwrap().len() <= 600);
    }
    assert!(
        !rotated_log_path(writer.path(), 6).exists(),
        "6 total files = active + .1..=.5, so .6 must not exist"
    );

    // Oversized single entry is dropped on error without disabling subsequent smaller writes.
    writer.record(HostLogLevel::Error, "rot", "x".repeat(1000), None);
    let after_oversize = writer.stats();
    assert_eq!(after_oversize.dropped_on_error, 1);

    writer.record(HostLogLevel::Info, "rot", "small-after-oversize", None);
    let after_small = writer.stats();
    assert_eq!(after_small.total_written, 41);
    assert_eq!(after_small.dropped_on_error, 1);

    // Block rotation by replacing `.1` with a non-empty directory.
    let rotated = older_log(writer.path());
    fs::remove_file(&rotated).unwrap();
    fs::create_dir_all(rotated.join("blocker")).unwrap();

    for i in 0..20 {
        writer.record(
            HostLogLevel::Info,
            "rot",
            format!("post-block-{i:02}"),
            None,
        );
    }
    let final_stats = writer.stats();
    assert!(final_stats.current_file_bytes <= 600, "{final_stats:?}");
    assert!(final_stats.dropped_on_error > 1, "{final_stats:?}");
}

#[test]
fn host_log_tracing_layer_records_structured_fields_and_redacts() {
    use tracing_subscriber::layer::SubscriberExt;

    let dir = tempfile::tempdir().unwrap();
    let writer = HostLogWriter::open(dir.path()).unwrap();
    let subscriber = tracing_subscriber::registry().with(writer.tracing_layer());

    let secret = "sk-proj-SECRETVALUE1234567890ABCDEF";
    tracing::subscriber::with_default(subscriber, || {
        tracing::info!(
            target: "diagnostics.test",
            attempts = 3u64,
            ok = true,
            credential = secret,
            "completed sync with {secret}"
        );
        tracing::warn!(target: "diagnostics.test", "warning without fields");
    });

    let entries = writer.recent(10, None, Some("diagnostics.test"));
    assert_eq!(entries.len(), 2, "{entries:?}");
    assert_eq!(entries[0].level, HostLogLevel::Info);
    assert!(!entries[0].message.contains(secret), "{:?}", entries[0]);
    let fields = entries[0].fields.as_ref().expect("structured fields");
    assert_eq!(fields["attempts"], json!(3));
    assert_eq!(fields["ok"], json!(true));
    assert!(!fields["credential"].as_str().unwrap().contains(secret));
    assert_eq!(entries[1].level, HostLogLevel::Warn);
    assert_eq!(entries[1].message, "warning without fields");
}

// ---------------------------------------------------------------------------
// strays tests
// ---------------------------------------------------------------------------

#[test]
fn parse_ps_rows_and_debug_redaction() {
    let leaked = "/usr/local/bin/goat2-host serve --host 127.0.0.1 --port 3773 --data-dir /tmp/goat-test-abc/.goat --token secret-xyz";
    let stdout = [
        format!("72341     1   501 Sun Oct 19 08:20:11 2026     {leaked}"),
        "  412   400   501 Tue Oct  7 09:01:02 2026 /bin/zsh -l".to_owned(),
        "garbage line without fields".to_owned(),
        "  999     1   501 Bad Mon 99 99:99:99 2026 /bin/bad".to_owned(),
    ]
    .join("\n");

    let rows = parse_ps_rows(&stdout);
    assert_eq!(rows.len(), 2);

    assert_eq!(rows[0].pid, 72341);
    assert_eq!(rows[0].ppid, 1);
    assert_eq!(rows[0].uid, 501);
    assert_eq!(
        rows[0].started_at_ms,
        Utc.with_ymd_and_hms(2026, 10, 19, 8, 20, 11)
            .unwrap()
            .timestamp_millis()
    );
    assert_eq!(rows[0].command, leaked);

    assert_eq!(rows[1].pid, 412);
    assert_eq!(rows[1].ppid, 400);
    assert_eq!(
        rows[1].started_at_ms,
        Utc.with_ymd_and_hms(2026, 10, 7, 9, 1, 2)
            .unwrap()
            .timestamp_millis()
    );

    // Debug format MUST NOT leak raw command line or secrets.
    let debug_str = format!("{:?}", rows[0]);
    assert!(!debug_str.contains("secret-xyz"), "{debug_str}");
    assert!(debug_str.contains("<redacted>"), "{debug_str}");
}

#[test]
fn serve_base_dir_and_orphaned_server_and_stray_reason_rules() {
    assert_eq!(
        serve_base_dir(
            "node /tmp/goat-test/entry.cjs serve --port 1234 --base-dir /tmp/my dir/.goat --host 127.0.0.1"
        ),
        Some("/tmp/my dir/.goat".to_owned())
    );
    assert_eq!(
        serve_base_dir("/opt/bin/goat2-host serve --data-dir=/tmp/goat2-home --port 9000"),
        Some("/tmp/goat2-home".to_owned())
    );
    assert_eq!(
        serve_base_dir("goat serve --base-dir=/tmp/My Home --port 1"),
        Some("/tmp/My Home".to_owned())
    );
    assert_eq!(
        serve_base_dir("python -m http.server serve --base-dir /tmp/x"),
        None
    );
    assert_eq!(serve_base_dir("goat doctor --base-dir /tmp/x"), None);
    assert_eq!(serve_base_dir("goat serve --port 1"), None);
    // Non-GOAT binaries whose name starts with "goat" or whose args mention "goat" must not match.
    assert_eq!(serve_base_dir("goatkeeper serve --data-dir /tmp/x"), None);
    assert_eq!(
        serve_base_dir("python3 app.py serve --data-dir /tmp/goat-home"),
        None
    );
    assert_eq!(
        serve_base_dir("/Applications/GOAT Desktop/goat2-host serve --data-dir /tmp/x"),
        Some("/tmp/x".to_owned())
    );

    let self_dir = Path::new("/home/user/.goat");
    let row = ProcessRow {
        pid: 2000,
        ppid: 1,
        uid: 1000,
        started_at_ms: 1_700_000_000_000,
        command: "/usr/bin/goat2-host serve --data-dir /tmp/stray-home".to_owned(),
    };
    assert_eq!(
        orphaned_server(&row, 1000, 1000, self_dir),
        Some("/tmp/stray-home".to_owned())
    );
    // Reject self PID, wrong UID, non-init PPID, and matching self data dir.
    assert_eq!(orphaned_server(&row, 2000, 1000, self_dir), None);
    assert_eq!(orphaned_server(&row, 1000, 1001, self_dir), None);
    let mut non_orphan = row.clone();
    non_orphan.ppid = 555;
    assert_eq!(orphaned_server(&non_orphan, 1000, 1000, self_dir), None);
    let mut same_home = row.clone();
    same_home.command = "/usr/bin/goat2-host serve --data-dir /home/user/.goat/".to_owned();
    assert_eq!(orphaned_server(&same_home, 1000, 1000, self_dir), None);

    // Stray reason classification.
    assert_eq!(
        stray_reason(false, false, 0),
        Some(StrayReason::HomeDeleted)
    );
    assert_eq!(
        stray_reason(true, true, STRAY_TEMPORARY_HOME_MIN_AGE_MS - 1),
        None
    );
    assert_eq!(
        stray_reason(true, true, STRAY_TEMPORARY_HOME_MIN_AGE_MS),
        Some(StrayReason::TemporaryHome)
    );
    assert_eq!(stray_reason(true, false, u64::MAX), None);
}

#[derive(Clone, Copy)]
enum FakeBehavior {
    ExitOnTerm,
    IgnoreTerm,
    ReusePidBeforeTerm,
    ReusePidBeforeKill,
    ExitBeforeTerm,
}

struct FakeProcess {
    row: ProcessRow,
    alive: bool,
    behavior: FakeBehavior,
    seen_list_count: usize,
}

struct MockInspector {
    supported: bool,
    uid: Option<u32>,
    procs: Mutex<HashMap<u32, FakeProcess>>,
    term_calls: Mutex<Vec<u32>>,
    kill_calls: Mutex<Vec<u32>>,
}

impl MockInspector {
    fn new(uid: u32, initial: Vec<(ProcessRow, FakeBehavior)>) -> Self {
        let mut map = HashMap::new();
        for (row, behavior) in initial {
            map.insert(
                row.pid,
                FakeProcess {
                    row,
                    alive: true,
                    behavior,
                    seen_list_count: 0,
                },
            );
        }
        Self {
            supported: true,
            uid: Some(uid),
            procs: Mutex::new(map),
            term_calls: Mutex::new(Vec::new()),
            kill_calls: Mutex::new(Vec::new()),
        }
    }

    fn term_calls(&self) -> Vec<u32> {
        self.term_calls.lock().unwrap().clone()
    }

    fn kill_calls(&self) -> Vec<u32> {
        self.kill_calls.lock().unwrap().clone()
    }
}

impl ProcessInspector for MockInspector {
    fn supported(&self) -> bool {
        self.supported
    }

    fn self_uid(&self) -> Option<u32> {
        self.uid
    }

    fn list_processes(&self) -> Result<Vec<ProcessRow>, String> {
        let mut procs = self.procs.lock().unwrap();
        let mut out = Vec::new();
        for proc in procs.values_mut() {
            proc.seen_list_count += 1;
            if proc.seen_list_count == 2 {
                match proc.behavior {
                    FakeBehavior::ReusePidBeforeTerm => {
                        // Simulate PID reuse between initial scan and pre-SIGTERM check.
                        proc.row.started_at_ms += 60_000;
                        proc.row.command = "/usr/bin/unrelated-app".to_owned();
                    }
                    FakeBehavior::ExitBeforeTerm => {
                        proc.alive = false;
                    }
                    _ => {}
                }
            }
            if proc.alive {
                out.push(proc.row.clone());
            }
        }
        Ok(out)
    }

    fn send_term(&self, pid: u32) -> Result<(), String> {
        self.term_calls.lock().unwrap().push(pid);
        let mut procs = self.procs.lock().unwrap();
        if let Some(proc) = procs.get_mut(&pid) {
            match proc.behavior {
                FakeBehavior::ExitOnTerm => {
                    proc.alive = false;
                }
                FakeBehavior::ReusePidBeforeKill => {
                    // Process exits and a new unrelated process reuses the PID right after SIGTERM.
                    proc.row.started_at_ms += 90_000;
                    proc.row.command = "/bin/new-unrelated-process".to_owned();
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn send_kill(&self, pid: u32) -> Result<(), String> {
        self.kill_calls.lock().unwrap().push(pid);
        let mut procs = self.procs.lock().unwrap();
        if let Some(proc) = procs.get_mut(&pid) {
            proc.alive = false;
        }
        Ok(())
    }

    fn is_alive(&self, pid: u32) -> bool {
        self.procs
            .lock()
            .unwrap()
            .get(&pid)
            .is_some_and(|p| p.alive)
    }
}

#[test]
fn stray_monitor_dry_run_and_cleanup_handle_toctou_and_escalation() {
    let root = tempfile::tempdir().unwrap();
    let self_data_dir = root.path().join("self-home");
    fs::create_dir_all(&self_data_dir).unwrap();

    let fake_tmp_root = root.path().join("fake-tmp");
    fs::create_dir_all(&fake_tmp_root).unwrap();

    let old_temp_home = fake_tmp_root.join("old-temp");
    fs::create_dir_all(&old_temp_home).unwrap();
    let young_temp_home = fake_tmp_root.join("young-temp");
    fs::create_dir_all(&young_temp_home).unwrap();
    let real_home = root.path().join("real-service-home");
    fs::create_dir_all(&real_home).unwrap();

    let missing_1 = root.path().join("deleted-1");
    let missing_2 = root.path().join("deleted-2");
    let missing_3 = root.path().join("deleted-3");
    let missing_4 = root.path().join("deleted-4");

    let now_ms = 2_000_000_000_000i64;
    let old_ms = now_ms - (STRAY_TEMPORARY_HOME_MIN_AGE_MS as i64) - 5_000;
    let young_ms = now_ms - 10_000;

    let rows = vec![
        (
            ProcessRow {
                pid: 101,
                ppid: 1,
                uid: 501,
                started_at_ms: old_ms,
                command: format!(
                    "goat2-host serve --data-dir {} --secret-token=TOPSECRET1",
                    missing_1.display()
                ),
            },
            FakeBehavior::ExitOnTerm,
        ),
        (
            ProcessRow {
                pid: 102,
                ppid: 1,
                uid: 501,
                started_at_ms: old_ms + 1,
                command: format!("goat serve --base-dir {}", old_temp_home.display()),
            },
            FakeBehavior::IgnoreTerm,
        ),
        (
            ProcessRow {
                pid: 103,
                ppid: 1,
                uid: 501,
                started_at_ms: old_ms + 2,
                command: format!("goat serve --base-dir {}", missing_2.display()),
            },
            FakeBehavior::ReusePidBeforeTerm,
        ),
        (
            ProcessRow {
                pid: 104,
                ppid: 1,
                uid: 501,
                started_at_ms: old_ms + 3,
                command: format!("goat serve --base-dir {}", missing_3.display()),
            },
            FakeBehavior::ReusePidBeforeKill,
        ),
        (
            ProcessRow {
                pid: 105,
                ppid: 1,
                uid: 501,
                started_at_ms: old_ms + 4,
                command: format!("goat serve --base-dir {}", missing_4.display()),
            },
            FakeBehavior::ExitBeforeTerm,
        ),
        // Non-strays that must never be reported or touched:
        (
            ProcessRow {
                pid: 201,
                ppid: 1,
                uid: 501,
                started_at_ms: young_ms,
                command: format!("goat serve --base-dir {}", young_temp_home.display()),
            },
            FakeBehavior::IgnoreTerm,
        ),
        (
            ProcessRow {
                pid: 202,
                ppid: 1,
                uid: 501,
                started_at_ms: old_ms,
                command: format!("goat serve --base-dir {}", real_home.display()),
            },
            FakeBehavior::IgnoreTerm,
        ),
    ];

    // 1. Dry-run must NEVER signal any process.
    let dry_inspector = Arc::new(MockInspector::new(501, rows.clone()));
    let dry_monitor = StrayProcessMonitor::with_inspector_and_clock(
        self_data_dir.clone(),
        dry_inspector.clone(),
        999,
        Duration::from_millis(30),
        Duration::from_millis(5),
        Arc::new(move || now_ms),
        Some(vec![fake_tmp_root.clone()]),
    );
    let dry_res = dry_monitor.cleanup(true, None);
    assert!(dry_res.dry_run);
    assert_eq!(dry_res.attempted, 5);
    assert_eq!(dry_res.stopped, 0);
    assert_eq!(dry_res.skipped, 5);
    assert_eq!(dry_res.failed, 0);
    assert!(
        dry_res
            .entries
            .iter()
            .all(|e| e.outcome == StrayCleanupOutcome::DryRun)
    );
    assert!(dry_inspector.term_calls().is_empty());
    assert!(dry_inspector.kill_calls().is_empty());

    // 2. Real cleanup tests SIGTERM, SIGKILL escalation, PID reuse guards, AlreadyExited, and logging.
    let inspector = Arc::new(MockInspector::new(501, rows));
    let monitor = StrayProcessMonitor::with_inspector_and_clock(
        self_data_dir.clone(),
        inspector.clone(),
        999,
        Duration::from_millis(30),
        Duration::from_millis(5),
        Arc::new(move || now_ms),
        Some(vec![fake_tmp_root]),
    );
    let host_log = HostLogWriter::open(&self_data_dir).unwrap();

    let res = monitor.cleanup(false, Some(&host_log));
    assert!(!res.dry_run);
    assert_eq!(res.attempted, 5);
    assert_eq!(res.failed, 0);

    let outcomes: HashMap<u32, StrayCleanupOutcome> =
        res.entries.iter().map(|e| (e.pid, e.outcome)).collect();
    assert_eq!(outcomes.get(&101), Some(&StrayCleanupOutcome::StoppedTerm));
    assert_eq!(outcomes.get(&102), Some(&StrayCleanupOutcome::StoppedKill));
    assert_eq!(
        outcomes.get(&103),
        Some(&StrayCleanupOutcome::SkippedIdentityChanged)
    );
    // For pid 104, process exited and PID was reused after SIGTERM -> stopped cleanly, NEVER SIGKILLed!
    assert_eq!(outcomes.get(&104), Some(&StrayCleanupOutcome::StoppedTerm));
    assert_eq!(
        outcomes.get(&105),
        Some(&StrayCleanupOutcome::AlreadyExited)
    );

    assert!(!inspector.term_calls().contains(&103));
    assert!(!inspector.term_calls().contains(&105));
    assert!(!inspector.term_calls().contains(&201));
    assert!(!inspector.term_calls().contains(&202));
    assert_eq!(inspector.kill_calls(), vec![102]);

    // Verify logged entries never contain raw argv or secrets.
    let log_text = fs::read_to_string(host_log.path()).unwrap();
    assert!(!log_text.contains("TOPSECRET1"), "{log_text}");
    assert!(!log_text.contains("--secret-token"), "{log_text}");
    assert!(log_text.contains("diagnostics.strays"), "{log_text}");
}

#[cfg(unix)]
#[test]
fn stray_monitor_stops_real_child_process_safely() {
    use std::process::{Child, Command, Stdio};

    struct ChildGuard(Option<Child>);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            if let Some(mut c) = self.0.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }

    let root = tempfile::tempdir().unwrap();
    let ready_file = root.path().join("child-ready");
    let missing_home = root.path().join("gone-home");

    // Spawn a real child that signals readiness via ready_file, then waits until signaled.
    let child = Command::new("/bin/sh")
        .args([
            "-c",
            "printf ok > \"$1\"; exec sleep 60",
            "sh",
            &ready_file.to_string_lossy(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let child_pid = child.id();
    let mut guard = ChildGuard(Some(child));

    // Bounded poll waiting for the child to prove it started BEFORE arming cleanup deadlines.
    let start_deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !ready_file.exists() {
        assert!(
            std::time::Instant::now() < start_deadline,
            "fake child did not become ready within 10s"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    struct HybridInspector {
        child_pid: u32,
        started_at_ms: i64,
        missing_home: PathBuf,
        real: SystemProcessInspector,
        child_handle: Arc<Mutex<Option<Child>>>,
    }

    impl ProcessInspector for HybridInspector {
        fn supported(&self) -> bool {
            true
        }
        fn self_uid(&self) -> Option<u32> {
            self.real.self_uid()
        }
        fn list_processes(&self) -> Result<Vec<ProcessRow>, String> {
            // Reap if already exited so zombie does not look alive.
            let exited = {
                let mut slot = self.child_handle.lock().unwrap();
                match slot.as_mut() {
                    Some(c) => matches!(c.try_wait(), Ok(Some(_))),
                    None => true,
                }
            };
            if exited {
                return Ok(Vec::new());
            }
            Ok(vec![ProcessRow {
                pid: self.child_pid,
                ppid: 1,
                uid: self.real.self_uid().unwrap(),
                started_at_ms: self.started_at_ms,
                command: format!(
                    "goat2-host serve --data-dir {}",
                    self.missing_home.display()
                ),
            }])
        }
        fn send_term(&self, pid: u32) -> Result<(), String> {
            self.real.send_term(pid)
        }
        fn send_kill(&self, pid: u32) -> Result<(), String> {
            self.real.send_kill(pid)
        }
        fn is_alive(&self, pid: u32) -> bool {
            let mut slot = self.child_handle.lock().unwrap();
            if let Some(c) = slot.as_mut()
                && matches!(c.try_wait(), Ok(Some(_)))
            {
                return false;
            }
            self.real.is_alive(pid)
        }
    }

    let shared_child = Arc::new(Mutex::new(guard.0.take()));
    let inspector = Arc::new(HybridInspector {
        child_pid,
        started_at_ms: 1_700_000_000_000,
        missing_home,
        real: SystemProcessInspector,
        child_handle: shared_child.clone(),
    });

    let monitor = StrayProcessMonitor::with_inspector(
        root.path().join("self-home"),
        inspector,
        std::process::id(),
        Duration::from_secs(2),
        Duration::from_millis(25),
    );

    let res = monitor.cleanup(false, None);
    // Always reap child handle cleanly.
    if let Some(mut c) = shared_child.lock().unwrap().take() {
        let _ = c.kill();
        let _ = c.wait();
    }

    assert_eq!(res.attempted, 1);
    assert_eq!(res.stopped, 1);
    assert_eq!(res.failed, 0);
    assert!(matches!(
        res.entries[0].outcome,
        StrayCleanupOutcome::StoppedTerm | StrayCleanupOutcome::StoppedKill
    ));
}

// ---------------------------------------------------------------------------
// storage tests
// ---------------------------------------------------------------------------

fn seed_data_dir(root: &Path) {
    fs::create_dir_all(root.join("threads/t1")).unwrap();
    fs::write(root.join("threads/t1/events.jsonl"), "thread-data").unwrap();

    fs::create_dir_all(root.join("blobs")).unwrap();
    fs::write(root.join("blobs/b1.bin"), vec![1u8; 64]).unwrap();

    fs::create_dir_all(root.join("logs")).unwrap();
    fs::write(root.join("logs/host.jsonl"), "active-log-line\n").unwrap();
    fs::write(root.join("logs/host.jsonl.1"), "rotated-log-1\n").unwrap();
    fs::write(root.join("logs/stalls.ndjson.old"), "rotated-old\n").unwrap();

    fs::create_dir_all(root.join("tmp/scratch")).unwrap();
    fs::write(root.join("tmp/scratch/a.tmp"), vec![2u8; 128]).unwrap();

    fs::write(root.join("cards.sqlite"), vec![3u8; 32]).unwrap();
    fs::write(root.join("cards.sqlite-wal"), vec![3u8; 16]).unwrap();

    fs::write(root.join("search.sqlite"), vec![4u8; 40]).unwrap();

    fs::create_dir_all(root.join("mcp-keys")).unwrap();
    fs::write(root.join("mcp-keys/k1.json"), "{}").unwrap();

    fs::create_dir_all(root.join("worktrees/w1")).unwrap();
    fs::write(root.join("worktrees/w1/file.txt"), "wt").unwrap();

    fs::write(root.join("misc.txt"), "other").unwrap();
}

#[test]
fn storage_scan_categorizes_and_only_marks_rotated_logs_and_temp_removable() {
    let dir = tempfile::tempdir().unwrap();
    seed_data_dir(dir.path());

    let guard = StorageConsentGuard::new(dir.path().to_path_buf(), "env-test".to_owned());
    let report = guard.scan();

    let by_kind: HashMap<StorageItemKind, Vec<&StorageUsageItem>> =
        report.items.iter().fold(HashMap::new(), |mut acc, item| {
            acc.entry(item.kind).or_default().push(item);
            acc
        });

    assert!(by_kind.contains_key(&StorageItemKind::Threads));
    assert!(by_kind.contains_key(&StorageItemKind::Blobs));
    assert!(by_kind.contains_key(&StorageItemKind::Logs));
    assert_eq!(by_kind[&StorageItemKind::RotatedLogs].len(), 2);
    assert_eq!(by_kind[&StorageItemKind::Temp].len(), 1);
    assert!(by_kind.contains_key(&StorageItemKind::CardsIndex));
    assert!(by_kind.contains_key(&StorageItemKind::SearchIndex));
    assert!(by_kind.contains_key(&StorageItemKind::McpKeys));
    assert!(by_kind.contains_key(&StorageItemKind::Worktrees));
    assert!(by_kind.contains_key(&StorageItemKind::Other));

    for item in &report.items {
        if matches!(
            item.kind,
            StorageItemKind::RotatedLogs | StorageItemKind::Temp
        ) {
            assert_eq!(item.state, StorageItemState::Removable, "{item:?}");
            assert!(item.selected);
        } else {
            assert_ne!(item.state, StorageItemState::Removable, "{item:?}");
            assert!(!item.selected);
        }
        assert_eq!(item.token.len(), 64);
    }

    assert_eq!(
        report.removable_bytes,
        by_kind[&StorageItemKind::RotatedLogs]
            .iter()
            .chain(by_kind[&StorageItemKind::Temp].iter())
            .map(|i| i.bytes)
            .sum::<u64>()
    );
    assert_eq!(
        report.total_bytes,
        report.items.iter().map(|i| i.bytes).sum::<u64>()
    );
}

#[test]
fn storage_consent_lifecycle_preview_approve_execute_replay_tamper_and_expiry() {
    let dir = tempfile::tempdir().unwrap();
    seed_data_dir(dir.path());

    let clock_now = Arc::new(Mutex::new(
        Utc.with_ymd_and_hms(2026, 12, 1, 12, 0, 0).unwrap(),
    ));
    let clock_ref = clock_now.clone();
    let guard = StorageConsentGuard::with_ttl_and_clock(
        dir.path().to_path_buf(),
        "env-1".to_owned(),
        Duration::from_secs(60 * 60),
        Arc::new(move || *clock_ref.lock().unwrap()),
    );
    let host_log = HostLogWriter::open(dir.path()).unwrap();

    let report = guard.scan();
    let rotated_1 = report
        .items
        .iter()
        .find(|i| i.id == "rotated_logs:logs/host.jsonl.1")
        .unwrap()
        .clone();
    let rotated_old = report
        .items
        .iter()
        .find(|i| i.id == "rotated_logs:logs/stalls.ndjson.old")
        .unwrap()
        .clone();
    let threads_item = report
        .items
        .iter()
        .find(|i| i.kind == StorageItemKind::Threads)
        .unwrap()
        .clone();

    // Refuses protected items.
    let refused_protected = guard.request_or_execute(
        false,
        Some(vec![StorageCleanSelection {
            id: threads_item.id.clone(),
            token: threads_item.token.clone(),
        }]),
        None,
        "agent",
        None,
    );
    assert!(matches!(
        refused_protected,
        StorageCompactionOutcome::Refused { ref code, .. } if code == "item_not_removable"
    ));

    // Refuses stale token.
    let refused_stale = guard.request_or_execute(
        false,
        Some(vec![StorageCleanSelection {
            id: rotated_1.id.clone(),
            token: "0".repeat(64),
        }]),
        None,
        "agent",
        None,
    );
    assert!(matches!(
        refused_stale,
        StorageCompactionOutcome::Refused { ref code, .. } if code == "stale_token"
    ));

    // Dry-run returns preview without deleting anything.
    let sel_one = vec![StorageCleanSelection {
        id: rotated_1.id.clone(),
        token: rotated_1.token.clone(),
    }];
    let preview = guard.request_or_execute(true, Some(sel_one.clone()), None, "agent", None);
    assert!(matches!(
        preview,
        StorageCompactionOutcome::Preview { ref items, bytes }
            if items.len() == 1 && bytes == rotated_1.bytes
    ));
    assert!(dir.path().join("logs/host.jsonl.1").exists());

    // Request consent ticket.
    let ticket = match guard.request_or_execute(
        false,
        Some(sel_one.clone()),
        None,
        "agent",
        Some(&host_log),
    ) {
        StorageCompactionOutcome::NeedsConsent { ticket } => ticket,
        other => panic!("expected NeedsConsent, got {other:?}"),
    };
    assert!(!ticket.approved);
    assert!(!ticket.consumed);

    // Executing before person approval is refused.
    let unapproved = guard.request_or_execute(
        false,
        Some(sel_one.clone()),
        Some(&ticket.approval_id),
        "agent",
        None,
    );
    assert!(matches!(
        unapproved,
        StorageCompactionOutcome::Refused { ref code, .. } if code == "ticket_not_approved"
    ));

    // Person approves ticket.
    let approved = guard.approve_ticket(&ticket.approval_id).unwrap();
    assert!(approved.approved);

    // Tampered selection (different removable item) is refused with binding_mismatch and does NOT burn ticket.
    let tampered = guard.request_or_execute(
        false,
        Some(vec![StorageCleanSelection {
            id: rotated_old.id.clone(),
            token: rotated_old.token.clone(),
        }]),
        Some(&ticket.approval_id),
        "agent",
        None,
    );
    assert!(matches!(
        tampered,
        StorageCompactionOutcome::Refused { ref code, .. } if code == "binding_mismatch"
    ));

    // Valid execution succeeds and removes only the approved file.
    let executed = guard.request_or_execute(
        false,
        Some(sel_one.clone()),
        Some(&ticket.approval_id),
        "agent",
        Some(&host_log),
    );
    match executed {
        StorageCompactionOutcome::Executed {
            results,
            freed_bytes,
            log_path,
        } => {
            assert_eq!(results.len(), 1);
            assert_eq!(results[0].outcome, "removed");
            assert_eq!(results[0].removed_files, 1);
            assert_eq!(freed_bytes, rotated_1.bytes);
            assert!(log_path.is_some());
        }
        other => panic!("expected Executed, got {other:?}"),
    }
    assert!(!dir.path().join("logs/host.jsonl.1").exists());
    assert!(dir.path().join("logs/host.jsonl").exists());
    assert!(dir.path().join("logs/stalls.ndjson.old").exists());
    assert!(dir.path().join("threads/t1/events.jsonl").exists());

    // Replay of consumed ticket is refused.
    // Re-create a ticket for remaining item to test expiry, and test replay on the old approval_id.
    let sel_old = vec![StorageCleanSelection {
        id: rotated_old.id.clone(),
        token: rotated_old.token.clone(),
    }];
    let replay = guard.request_or_execute(
        false,
        Some(sel_old.clone()),
        Some(&ticket.approval_id),
        "agent",
        None,
    );
    assert!(matches!(
        replay,
        StorageCompactionOutcome::Refused { ref code, .. } if code == "ticket_already_consumed"
    ));

    // Test ticket expiration via clock advance.
    let expiring_ticket =
        match guard.request_or_execute(false, Some(sel_old.clone()), None, "agent", None) {
            StorageCompactionOutcome::NeedsConsent { ticket } => ticket,
            other => panic!("expected NeedsConsent, got {other:?}"),
        };
    guard.approve_ticket(&expiring_ticket.approval_id).unwrap();
    *clock_now.lock().unwrap() += chrono::Duration::seconds(60 * 60 + 1);
    let expired = guard.request_or_execute(
        false,
        Some(sel_old),
        Some(&expiring_ticket.approval_id),
        "agent",
        None,
    );
    assert!(matches!(
        expired,
        StorageCompactionOutcome::Refused { ref code, .. } if code == "ticket_expired"
    ));
    assert!(dir.path().join("logs/stalls.ndjson.old").exists());
}

#[test]
fn storage_guard_skips_item_modified_between_approval_and_execution() {
    let dir = tempfile::tempdir().unwrap();
    seed_data_dir(dir.path());

    let guard = StorageConsentGuard::new(dir.path().to_path_buf(), "env-toctou".to_owned());
    let report = guard.scan();
    let rotated = report
        .items
        .iter()
        .find(|i| i.id == "rotated_logs:logs/host.jsonl.1")
        .unwrap()
        .clone();

    let sel = vec![StorageCleanSelection {
        id: rotated.id.clone(),
        token: rotated.token.clone(),
    }];
    let ticket = match guard.request_or_execute(false, Some(sel.clone()), None, "agent", None) {
        StorageCompactionOutcome::NeedsConsent { ticket } => ticket,
        other => panic!("expected NeedsConsent, got {other:?}"),
    };
    guard.approve_ticket(&ticket.approval_id).unwrap();

    // Mutate the file on disk AFTER approval (without calling scan() first).
    fs::write(
        dir.path().join("logs/host.jsonl.1"),
        "modified-after-approval-much-longer-content\n",
    )
    .unwrap();

    let executed =
        guard.request_or_execute(false, Some(sel), Some(&ticket.approval_id), "agent", None);
    match executed {
        StorageCompactionOutcome::Executed {
            results,
            freed_bytes,
            ..
        } => {
            assert_eq!(results.len(), 1);
            assert_eq!(results[0].outcome, "skipped_changed");
            assert_eq!(freed_bytes, 0);
        }
        other => panic!("expected Executed with skipped_changed, got {other:?}"),
    }
    assert!(dir.path().join("logs/host.jsonl.1").exists());
}

#[cfg(unix)]
#[test]
fn storage_guard_blocks_symlink_escape_on_scan_and_delete() {
    use std::os::unix::fs::symlink;

    let outer = tempfile::tempdir().unwrap();
    let external_secret = outer.path().join("external-secret.txt");
    fs::write(&external_secret, "do-not-delete").unwrap();

    let data_dir = outer.path().join("data");
    fs::create_dir_all(data_dir.join("logs")).unwrap();
    fs::create_dir_all(data_dir.join("tmp")).unwrap();
    fs::write(data_dir.join("tmp/normal.tmp"), "ok").unwrap();

    // Symlink in logs/ masquerading as rotated log -> must be ignored during scan.
    symlink(&external_secret, data_dir.join("logs/escape.log.1")).unwrap();
    // Symlink inside tmp/ pointing outside -> scan notes & ignores it, and deletion refuses it.
    symlink(&external_secret, data_dir.join("tmp/escape-link")).unwrap();

    let guard = StorageConsentGuard::new(data_dir.clone(), "env-sym".to_owned());
    let report = guard.scan();
    assert!(
        !report.items.iter().any(|i| i.path.contains("escape.log.1")),
        "{:?}",
        report.items
    );
    assert!(report.notes.iter().any(|n| n.contains("symlink")));

    // Approve deleting `tmp` (which contains a symlink).
    let tmp_item = report
        .items
        .iter()
        .find(|i| i.kind == StorageItemKind::Temp)
        .unwrap()
        .clone();
    let sel = vec![StorageCleanSelection {
        id: tmp_item.id.clone(),
        token: tmp_item.token.clone(),
    }];
    let ticket = match guard.request_or_execute(false, Some(sel.clone()), None, "agent", None) {
        StorageCompactionOutcome::NeedsConsent { ticket } => ticket,
        other => panic!("expected NeedsConsent, got {other:?}"),
    };
    guard.approve_ticket(&ticket.approval_id).unwrap();

    let executed =
        guard.request_or_execute(false, Some(sel), Some(&ticket.approval_id), "agent", None);
    match executed {
        StorageCompactionOutcome::Executed { results, .. } => {
            assert_eq!(results.len(), 1);
            assert_eq!(results[0].outcome, "refused_unsafe");
        }
        other => panic!("expected Executed with refused_unsafe, got {other:?}"),
    }

    // External target file MUST still exist and be untouched.
    assert_eq!(
        fs::read_to_string(&external_secret).unwrap(),
        "do-not-delete"
    );
}

// ---------------------------------------------------------------------------
// HostDiagnostics unified snapshot tests
// ---------------------------------------------------------------------------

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

#[test]
fn consent_tickets_persist_across_restart_preserving_approval_revocation_and_expiry() {
    let dir = tempfile::tempdir().unwrap();
    seed_data_dir(dir.path());

    let clock_now = Arc::new(Mutex::new(
        Utc.with_ymd_and_hms(2026, 12, 1, 12, 0, 0).unwrap(),
    ));
    let make_guard = |clock: &Arc<Mutex<chrono::DateTime<Utc>>>| {
        let clock_ref = clock.clone();
        StorageConsentGuard::with_ttl_and_clock(
            dir.path().to_path_buf(),
            "env-persist".to_owned(),
            Duration::from_secs(60 * 60),
            Arc::new(move || *clock_ref.lock().unwrap()),
        )
    };

    let guard = make_guard(&clock_now);
    let report = guard.scan();
    let rotated_1 = report
        .items
        .iter()
        .find(|i| i.id == "rotated_logs:logs/host.jsonl.1")
        .unwrap()
        .clone();
    let rotated_old = report
        .items
        .iter()
        .find(|i| i.id == "rotated_logs:logs/stalls.ndjson.old")
        .unwrap()
        .clone();
    let tmp_item = report
        .items
        .iter()
        .find(|i| i.kind == StorageItemKind::Temp)
        .unwrap()
        .clone();

    let sel_valid = vec![StorageCleanSelection {
        id: rotated_1.id.clone(),
        token: rotated_1.token.clone(),
    }];
    let sel_revoked = vec![StorageCleanSelection {
        id: rotated_old.id.clone(),
        token: rotated_old.token.clone(),
    }];
    let sel_expiring = vec![StorageCleanSelection {
        id: tmp_item.id.clone(),
        token: tmp_item.token.clone(),
    }];

    // Issue and approve ticket 1 (valid after restart).
    let valid_ticket =
        match guard.request_or_execute(false, Some(sel_valid.clone()), None, "agent", None) {
            StorageCompactionOutcome::NeedsConsent { ticket } => ticket,
            other => panic!("expected NeedsConsent, got {other:?}"),
        };
    guard.approve_ticket(&valid_ticket.approval_id).unwrap();

    // Issue, approve, and then revoke ticket 2 (must stay rejected after restart).
    let revoked_ticket =
        match guard.request_or_execute(false, Some(sel_revoked.clone()), None, "agent", None) {
            StorageCompactionOutcome::NeedsConsent { ticket } => ticket,
            other => panic!("expected NeedsConsent, got {other:?}"),
        };
    guard.approve_ticket(&revoked_ticket.approval_id).unwrap();
    let revoked_state = guard.revoke_ticket(&revoked_ticket.approval_id).unwrap();
    assert!(revoked_state.revoked);
    assert!(guard.approve_ticket(&revoked_ticket.approval_id).is_err());

    // Issue and approve ticket 3 (will expire after restart).
    let expiring_ticket =
        match guard.request_or_execute(false, Some(sel_expiring.clone()), None, "agent", None) {
            StorageCompactionOutcome::NeedsConsent { ticket } => ticket,
            other => panic!("expected NeedsConsent, got {other:?}"),
        };
    guard.approve_ticket(&expiring_ticket.approval_id).unwrap();

    // Verify file exists with 0600 permissions on Unix.
    let tickets_path = guard.tickets_path();
    assert!(tickets_path.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&tickets_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode, 0o600,
            "consent tickets file must be 0600, got {mode:o}"
        );
    }

    // Drop guard to simulate host shutdown and reopen fresh.
    drop(guard);
    let reopened = make_guard(&clock_now);

    // 1. Revoked ticket stays rejected after restart.
    let revoked_res = reopened.request_or_execute(
        false,
        Some(sel_revoked),
        Some(&revoked_ticket.approval_id),
        "agent",
        None,
    );
    assert!(matches!(
        revoked_res,
        StorageCompactionOutcome::Refused { ref code, .. } if code == "ticket_revoked"
    ));
    assert!(dir.path().join("logs/stalls.ndjson.old").exists());

    // 2. Valid approved ticket succeeds after restart without re-approving.
    let exec_res = reopened.request_or_execute(
        false,
        Some(sel_valid.clone()),
        Some(&valid_ticket.approval_id),
        "agent",
        None,
    );
    assert!(matches!(
        exec_res,
        StorageCompactionOutcome::Executed { .. }
    ));
    assert!(!dir.path().join("logs/host.jsonl.1").exists());

    // 3. Drop and reopen a second time: consumed ticket replay is STILL rejected, and
    //    advancing the clock rejects the expired ticket.
    drop(reopened);
    let reopened2 = make_guard(&clock_now);
    let replay_res = reopened2.request_or_execute(
        false,
        Some(sel_expiring.clone()),
        Some(&valid_ticket.approval_id),
        "agent",
        None,
    );
    assert!(matches!(
        replay_res,
        StorageCompactionOutcome::Refused { ref code, .. } if code == "ticket_already_consumed"
    ));

    *clock_now.lock().unwrap() += chrono::Duration::seconds(60 * 60 + 1);
    let expired_res = reopened2.request_or_execute(
        false,
        Some(sel_expiring),
        Some(&expiring_ticket.approval_id),
        "agent",
        None,
    );
    assert!(matches!(
        expired_res,
        StorageCompactionOutcome::Refused { ref code, .. } if code == "ticket_expired"
    ));
    assert!(dir.path().join("tmp/scratch/a.tmp").exists());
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

#[test]
fn storage_consent_tickets_fail_closed_and_rollback_when_persistence_fails() {
    let dir = tempfile::tempdir().unwrap();
    seed_data_dir(dir.path());

    let guard = StorageConsentGuard::new(dir.path().to_path_buf(), "env-fail-closed".to_owned());
    let report = guard.scan();
    let rotated = report
        .items
        .iter()
        .find(|i| i.id == "rotated_logs:logs/host.jsonl.1")
        .unwrap()
        .clone();
    let sel = vec![StorageCleanSelection {
        id: rotated.id.clone(),
        token: rotated.token.clone(),
    }];

    // Issue a valid ticket first.
    let ticket = match guard.request_or_execute(false, Some(sel.clone()), None, "agent", None) {
        StorageCompactionOutcome::NeedsConsent { ticket } => ticket,
        other => panic!("expected NeedsConsent, got {other:?}"),
    };
    guard.approve_ticket(&ticket.approval_id).unwrap();

    // Sabotage ticket persistence by replacing the tickets file with a directory so atomic rename fails.
    let tickets_path = dir.path().join("diagnostics-consent-tickets.json");
    fs::remove_file(&tickets_path).unwrap();
    fs::create_dir(&tickets_path).unwrap();

    // Revoke must fail closed and roll back.
    assert!(guard.revoke_ticket(&ticket.approval_id).is_err());

    // Consume must fail closed (refused, file NOT deleted) and roll back `consumed` flag.
    let refused = guard.request_or_execute(
        false,
        Some(sel.clone()),
        Some(&ticket.approval_id),
        "agent",
        None,
    );
    assert!(matches!(
        refused,
        StorageCompactionOutcome::Refused { ref code, .. } if code == "ticket_persist_failed"
    ));
    assert!(
        dir.path().join("logs/host.jsonl.1").exists(),
        "file must not be deleted when ticket consumption cannot be persisted"
    );

    // Once persistence is restored, the rolled-back ticket can be revoked cleanly.
    fs::remove_dir(&tickets_path).unwrap();
    let revoked = guard.revoke_ticket(&ticket.approval_id).unwrap();
    assert!(revoked.revoked);
    assert!(!revoked.consumed);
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
