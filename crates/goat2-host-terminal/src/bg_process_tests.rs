//! Unit & regression tests for host-managed background process runner security, concurrency,
//! descendant teardown, and deterministic wake handoff. Unix only: `bg_process.rs` includes this module under
//! `cfg(all(test, unix))`.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use goat2_contracts::ThreadId;
use goat2_host_kit::process_bg::{BgProcessStatus, ProcessMode, ProcessWakeMode};

use super::{BgProcessManager, BgProcessStartParams, BgProcessWakeSink, WakeFuture};

#[derive(Default)]
pub(super) struct RecordingSink {
    wakes: Mutex<Vec<(String, String, ProcessWakeMode)>>,
}

impl BgProcessWakeSink for RecordingSink {
    fn deliver_wake(
        &self,
        _thread_id: ThreadId,
        wake_id: String,
        text: String,
        wake_mode: ProcessWakeMode,
    ) -> WakeFuture {
        self.wakes.lock().unwrap().push((wake_id, text, wake_mode));
        Box::pin(async { Ok(()) })
    }

    fn notify_changed(&self, _thread_id: &ThreadId) {}
}

pub(super) fn base_params(
    tmp: &tempfile::TempDir,
    thread_id: &str,
    command: &str,
    key: &str,
) -> BgProcessStartParams {
    BgProcessStartParams {
        thread_id: ThreadId::new(thread_id),
        data_dir: tmp.path().join("data"),
        command: command.to_owned(),
        cwd: tmp.path().to_path_buf(),
        label: None,
        wait_ms: Some(5_000),
        timeout_ms: None,
        mode: ProcessMode::Completion,
        match_pattern: None,
        wake_mode: ProcessWakeMode::Followup,
        client_request_id: key.to_owned(),
    }
}

#[tokio::test]
async fn spool_file_and_labels_redact_secrets_including_split_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = BgProcessManager::new();
    let sink = Arc::new(RecordingSink::default());
    let secret = "sk-proj-SPLITSECRET1234567890ABCD";

    // Split secret across two separate printf writes on the same line, and also put it in command
    // so both the command-derived label and the on-disk spool file are verified.
    let mut params = base_params(
        &tmp,
        "thr_redact",
        "printf 'token=sk-proj-SPLIT'; sleep 0.05; printf 'SECRET1234567890ABCD\\n'",
        "redact-1",
    );
    params.label = Some(format!("Deploy with {secret}"));

    let snap = mgr.start(sink.clone(), params).await.unwrap();
    assert_eq!(snap.status, BgProcessStatus::Completed);
    assert!(
        !snap.label.contains(secret),
        "explicit label must redact secret: {}",
        snap.label
    );
    let output = snap.output.as_deref().unwrap_or_default();
    assert!(
        !output.contains(secret),
        "snapshot output leaked secret: {output}"
    );
    assert!(
        output.contains("token="),
        "non-secret snapshot output preserved: {output}"
    );

    let log_path = snap.log_path.expect("log path created");
    let on_disk = std::fs::read_to_string(&log_path).expect("spool file readable");
    assert!(
        !on_disk.contains(secret),
        "on-disk spool file must never store raw secrets: {on_disk}"
    );
    assert!(
        on_disk.contains("token="),
        "non-secret text preserved: {on_disk}"
    );

    // Also test command-derived label redaction when explicit label is None.
    let derived_params = base_params(
        &tmp,
        "thr_redact",
        &format!("printf 'ok\\n' # {secret}"),
        "redact-2",
    );
    let derived = mgr.start(sink.clone(), derived_params).await.unwrap();
    assert!(
        !derived.label.contains(secret),
        "command-derived label must redact secret: {}",
        derived.label
    );

    // Inline wait handshake must deterministically suppress duplicate completion wakes.
    assert!(
        sink.wakes.lock().unwrap().is_empty(),
        "inline-claimed completions must never emit completion wakes"
    );
}

#[tokio::test]
async fn concurrent_retries_with_same_idempotency_key_execute_once() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = Arc::new(BgProcessManager::new());
    let sink = Arc::new(RecordingSink::default());
    let counter_file = tmp.path().join("exec.count");

    let cmd = format!("echo x >> '{}'; sleep 0.1", counter_file.display());
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let mgr = Arc::clone(&mgr);
        let sink = Arc::clone(&sink);
        let mut p = base_params(&tmp, "thr_idem", &cmd, "same-key-concurrent");
        p.wait_ms = Some(0);
        tasks.push(tokio::spawn(async move { mgr.start(sink, p).await }));
    }

    let mut ids = Vec::new();
    for t in tasks {
        let snap = t.await.unwrap().unwrap();
        ids.push(snap.process_id);
    }
    let first = &ids[0];
    assert!(
        ids.iter().all(|id| id == first),
        "all concurrent retries must observe the same processId: {ids:?}"
    );

    // Wait for completion, then verify the command ran strictly once.
    // discipline-allow: test-wall-clock bounded 10s poll deadline waiting for spawned process completion
    let deadline = Instant::now() + Duration::from_secs(10);
    while !mgr.list(&ThreadId::new("thr_idem"), false).is_empty() {
        // discipline-allow: test-wall-clock bounded 10s poll deadline waiting for spawned process completion
        assert!(Instant::now() < deadline, "process never finished");
        // discipline-allow: test-fixed-sleep bounded poll interval inside 10s completion loop
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let lines = std::fs::read_to_string(&counter_file).unwrap_or_default();
    assert_eq!(
        lines.lines().count(),
        1,
        "command executed more than once: {lines:?}"
    );
}

#[tokio::test]
async fn stop_kills_sigterm_ignoring_descendant_that_outlives_shell() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = BgProcessManager::new();
    let sink = Arc::new(RecordingSink::default());
    let pid_file = tmp.path().join("descendant.pid");
    let ready_file = tmp.path().join("descendant.ready");

    // Spawn a descendant that ignores SIGTERM; parent shell exits immediately on SIGTERM while
    // the descendant stays alive unless the supervisor escalates SIGKILL to the process group.
    let cmd = format!(
        "(trap '' TERM; sleep 60) & child=$!; echo $child > '{}'; touch '{}'; wait $child",
        pid_file.display(),
        ready_file.display()
    );
    let mut params = base_params(&tmp, "thr_tree", &cmd, "tree-1");
    params.wait_ms = Some(0);

    let snap = mgr.start(sink.clone(), params).await.unwrap();

    // Wait until descendant proves startup before arming stop (AGENTS.md fake-child rule).
    let start = Instant::now();
    while !ready_file.exists() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "descendant never started"
        );
        // discipline-allow: test-fixed-sleep bounded poll interval waiting for descendant startup marker (10s deadline)
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let desc_pid: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_eq!(
        unsafe { libc::kill(desc_pid, 0) },
        0,
        "descendant should be alive before stop"
    );

    let stopped = mgr
        .stop(sink.as_ref(), &ThreadId::new("thr_tree"), &snap.process_id)
        .await
        .unwrap();
    assert_eq!(stopped.status, BgProcessStatus::Stopped);

    // Descendant must be dead after stop returns (escalated SIGKILL to -pgid).
    let check_deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let rc = unsafe { libc::kill(desc_pid, 0) };
        if rc != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
            break;
        }
        assert!(
            Instant::now() < check_deadline,
            "descendant pid {desc_pid} survived process.stop"
        );
        // discipline-allow: test-fixed-sleep bounded poll interval verifying SIGKILL reaped descendant PID (2s deadline)
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[tokio::test]
async fn monitor_bounds_unterminated_long_stream_without_unbounded_growth() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = BgProcessManager::new();
    let sink = Arc::new(RecordingSink::default());

    // Emit 160 KiB of 'A' with zero newlines in monitor mode.
    let mut params = base_params(
        &tmp,
        "thr_longline",
        "head -c 163840 /dev/zero | tr '\\0' 'A'",
        "long-1",
    );
    params.mode = ProcessMode::Monitor;
    params.match_pattern = Some("AAAA".into());
    params.wait_ms = Some(5_000);

    let snap = mgr.start(sink.clone(), params).await.unwrap();
    assert_eq!(snap.status, BgProcessStatus::Completed);
    assert!(snap.output_bytes >= 163_840);
}

#[tokio::test]
async fn redacts_secret_straddling_forced_64kib_split_boundary() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = BgProcessManager::new();
    let sink = Arc::new(RecordingSink::default());
    let secret_a = "sk-proj-SPLITBOUNDARYA1234567890ABCD";
    let secret_b = "sk-proj-READBOUNDARYB1234567890EFGH";

    // Case A: secret_a straddles the 65536 - 256 = 65280 forced-split point.
    // Case B: secret_b straddles the 65536 read-window boundary (kept in the 256-byte tail).
    // Zero newlines across the entire ~68 KiB stream.
    let cmd = format!(
        "head -c 65265 /dev/zero | tr '\\0' 'A'; printf ' key={secret_a} '; head -c 210 /dev/zero | tr '\\0' 'M'; printf ' key={secret_b} '; head -c 2000 /dev/zero | tr '\\0' 'B'"
    );
    let params = base_params(&tmp, "thr_split", &cmd, "split-boundary-1");

    let snap = mgr.start(sink.clone(), params).await.unwrap();
    assert_eq!(snap.status, BgProcessStatus::Completed);
    let output = snap.output.as_deref().unwrap_or_default();
    assert!(
        !output.contains(secret_a) && !output.contains(secret_b),
        "snapshot output leaked boundary-straddling secret"
    );
    let log_path = snap.log_path.expect("log path created");
    let on_disk = std::fs::read_to_string(&log_path).expect("spool readable");
    assert!(
        !on_disk.contains(secret_a) && !on_disk.contains(secret_b),
        "spool file leaked secret straddling forced 64 KiB split or read boundary"
    );
}

#[tokio::test]
async fn normal_shell_exit_cleans_up_orphaned_background_descendant() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = BgProcessManager::new();
    let sink = Arc::new(RecordingSink::default());
    let pid_file = tmp.path().join("orphan.pid");

    // Shell backgrounds a long-lived child and exits 0 immediately; supervisor must reap the
    // leftover process group so no orphan survives completion.
    let cmd = format!(
        "(sleep 60 </dev/null >/dev/null 2>&1) & echo $! > '{}'; exit 0",
        pid_file.display()
    );
    let params = base_params(&tmp, "thr_orphan", &cmd, "orphan-1");

    let snap = mgr.start(sink.clone(), params).await.unwrap();
    assert_eq!(snap.status, BgProcessStatus::Completed);

    let orphan_pid: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let rc = unsafe { libc::kill(orphan_pid, 0) };
    assert!(
        rc != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH),
        "orphaned descendant pid {orphan_pid} survived normal shell exit"
    );
}

#[tokio::test]
async fn inline_wait_timeout_boundary_never_double_delivers_or_drops_completion() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = BgProcessManager::new();

    // Run 12 tight-boundary jobs where runtime (~35ms) races waitMs (25ms): for EVERY job,
    // either `start` returns Completed with 0 wakes, OR `start` returns Running and exactly 1 wake
    // arrives — never both and never neither.
    for i in 0..12 {
        let sink = Arc::new(RecordingSink::default());
        let mut params = base_params(
            &tmp,
            "thr_race",
            "sleep 0.035; printf 'done\\n'",
            &format!("race-{i}"),
        );
        params.wait_ms = Some(25);
        let snap = mgr.start(sink.clone(), params).await.unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        if snap.status.is_terminal() {
            // discipline-allow: test-fixed-sleep negative assertion window confirming no duplicate wake after inline claim
            tokio::time::sleep(Duration::from_millis(80)).await;
            let wakes = sink.wakes.lock().unwrap().len();
            assert_eq!(
                wakes, 0,
                "iter {i}: inline-returned terminal snapshot must not also emit completion wake"
            );
        } else {
            assert_eq!(snap.status, BgProcessStatus::Running);
            while sink.wakes.lock().unwrap().is_empty() {
                assert!(
                    Instant::now() < deadline,
                    "iter {i}: running snapshot must eventually receive exactly one completion wake"
                );
                // discipline-allow: test-fixed-sleep bounded poll interval waiting for completion wake (5s deadline)
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
            // discipline-allow: test-fixed-sleep negative assertion window confirming no second duplicate wake arrives
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert_eq!(
                sink.wakes.lock().unwrap().len(),
                1,
                "iter {i}: expected exactly 1 completion wake"
            );
        }
    }
}

#[tokio::test]
async fn long_output_keeps_start_end_exit_code_and_the_whole_log() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = BgProcessManager::new();
    let sink = Arc::new(RecordingSink::default());
    let command = "echo START; seq 1 20000; echo 'error: last line'; exit 3";
    let params = base_params(&tmp, "thr_long", command, "long-output-1");
    let snap = mgr.start(sink.clone(), params).await.unwrap();
    assert_eq!(snap.exit_code, Some(3));
    let output = snap.output.as_deref().unwrap();
    assert!(output.starts_with("START\n1\n"), "{output}");
    assert!(output.ends_with("20000\nerror: last line\n"), "{output}");
    assert!(output.len() < 16 * 1024 + 100);
    let marker = format!("[... {} bytes omitted ...]\n", snap.omitted_bytes);
    let (head, tail) = output
        .split_once(&marker)
        .expect("one marker with the count");
    assert_eq!(
        snap.omitted_bytes,
        snap.output_bytes - (head.len() + tail.len()) as u64,
        "every byte is shown or counted"
    );
    let log = std::fs::read_to_string(snap.log_path.unwrap()).unwrap();
    assert_eq!(log.len() as u64, snap.output_bytes);

    let thread = ThreadId::new("thr_long");
    let tail = mgr.read(&thread, &snap.process_id, Some(32)).unwrap();
    assert!(log.ends_with(tail.output.as_deref().unwrap()));
    assert_eq!(tail.output.unwrap().len(), 32);
    let both = mgr.read(&thread, &snap.process_id, None).unwrap();
    assert_eq!(both.output.as_deref(), Some(output));
}
