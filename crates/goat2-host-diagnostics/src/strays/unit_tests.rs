use std::fs;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;

use super::ps::{PsOutput, parse_ps_output};
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

struct PsOutputInspector {
    uid: u32,
    output: PsOutput,
    term_calls: AtomicUsize,
    kill_calls: AtomicUsize,
}

impl ProcessInspector for PsOutputInspector {
    fn supported(&self) -> bool {
        true
    }

    fn self_uid(&self) -> Option<u32> {
        Some(self.uid)
    }

    fn list_processes(&self) -> Result<Vec<ProcessRow>, String> {
        parse_ps_output(&self.output)
    }

    fn send_term(&self, _pid: u32) -> Result<(), String> {
        self.term_calls.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn send_kill(&self, _pid: u32) -> Result<(), String> {
        self.kill_calls.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn is_alive(&self, _pid: u32) -> bool {
        true
    }
}

#[test]
fn parse_ps_output_fails_closed_when_truncated_producing_zero_candidates_and_signals() {
    let root = tempfile::tempdir().unwrap();
    let self_data_dir = root.path().join("self-home");
    fs::create_dir_all(&self_data_dir).unwrap();
    let missing_home = root.path().join("deleted-home");

    // Live child (ppid=4242) whose parent row 4242 was truncated away from ps output.
    let stdout = format!(
        "72341  4242   501 Sun Oct 19 08:20:11 2026 /usr/local/bin/goat2-host serve --data-dir {}\n",
        missing_home.display()
    );

    // Non-truncated output parses normally.
    let ok_rows = parse_ps_output(&PsOutput {
        stdout: stdout.clone(),
        truncated: false,
    })
    .expect("non-truncated ps output must parse");
    assert_eq!(ok_rows.len(), 1);
    assert_eq!(ok_rows[0].pid, 72341);

    // Truncated output MUST fail closed with an error.
    let err = parse_ps_output(&PsOutput {
        stdout: stdout.clone(),
        truncated: true,
    })
    .expect_err("truncated ps output must fail closed");
    assert!(
        err.contains("8 MiB") || err.contains("partial"),
        "unexpected error message: {err}"
    );

    // End-to-end through StrayProcessMonitor: 0 stray candidates and 0 signals.
    let inspector = Arc::new(PsOutputInspector {
        uid: 501,
        output: PsOutput {
            stdout,
            truncated: true,
        },
        term_calls: AtomicUsize::new(0),
        kill_calls: AtomicUsize::new(0),
    });
    let fake_tmp_root = root.path().join("unrelated-tmp");
    let monitor = StrayProcessMonitor::with_inspector_and_clock(
        self_data_dir,
        inspector.clone(),
        999,
        Duration::from_millis(20),
        Duration::from_millis(5),
        Arc::new(|| Utc::now().timestamp_millis()),
        Some(vec![fake_tmp_root]),
    );

    let report = monitor.scan();
    assert!(report.supported);
    assert!(report.strays.is_empty(), "expected 0 strays: {report:?}");
    assert!(report.error.is_some(), "expected scan error: {report:?}");

    let cleanup = monitor.cleanup(false, None);
    assert_eq!(cleanup.attempted, 0);
    assert_eq!(cleanup.stopped, 0);
    assert_eq!(cleanup.failed, 0);
    assert!(cleanup.entries.is_empty());
    assert_eq!(inspector.term_calls.load(Ordering::SeqCst), 0);
    assert_eq!(inspector.kill_calls.load(Ordering::SeqCst), 0);
}

#[test]
fn stray_monitor_never_kills_ssh_wrappers_relative_dirs_or_short_flag_servers() {
    let root = tempfile::tempdir().unwrap();
    let self_data_dir = root.path().join("self-home");
    let live_home = root.path().join("live-home");
    fs::create_dir_all(&self_data_dir).unwrap();
    fs::create_dir_all(&live_home).unwrap();
    let missing = root.path().join("missing-remote-home");

    let stdout = [
        format!(
            "71001     1   501 Sun Oct 19 08:20:11 2026 ssh goat serve --data-dir {}",
            missing.display()
        ),
        format!(
            "71002     1   501 Sun Oct 19 08:20:11 2026 /usr/bin/ssh prod-box /usr/local/bin/goat2-host serve --data-dir {}",
            missing.display()
        ),
        "71003     1   501 Sun Oct 19 08:20:11 2026 goat2-host serve --data-dir ./nonexistent-relative-home".to_owned(),
        format!(
            "71004     1   501 Sun Oct 19 08:20:11 2026 goat2-host serve --data-dir {} -p 8080",
            live_home.display()
        ),
        format!(
            "71005     1   501 Sun Oct 19 08:20:11 2026 goat2-host serve --data-dir {} -- extra",
            live_home.display()
        ),
    ]
    .join("\n");

    let inspector = Arc::new(PsOutputInspector {
        uid: 501,
        output: PsOutput {
            stdout,
            truncated: false,
        },
        term_calls: AtomicUsize::new(0),
        kill_calls: AtomicUsize::new(0),
    });
    let fake_tmp_root = root.path().join("unrelated-tmp");
    let monitor = StrayProcessMonitor::with_inspector_and_clock(
        self_data_dir,
        inspector.clone(),
        999,
        Duration::from_millis(20),
        Duration::from_millis(5),
        Arc::new(|| Utc::now().timestamp_millis()),
        Some(vec![fake_tmp_root]),
    );

    let report = monitor.scan();
    assert!(
        report.strays.is_empty(),
        "false-positive strays detected: {:?}",
        report.strays
    );

    let cleanup = monitor.cleanup(false, None);
    assert_eq!(cleanup.attempted, 0);
    assert_eq!(cleanup.stopped, 0);
    assert_eq!(inspector.term_calls.load(Ordering::SeqCst), 0);
    assert_eq!(inspector.kill_calls.load(Ordering::SeqCst), 0);
}
