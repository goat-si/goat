use super::*;
use crate::screen::app_port::{AppBinding, AppLimits};
use goat2_contracts::{RunId, ThreadId};
use std::sync::Arc;

fn context() -> AppCallCtx {
    AppCallCtx {
        thread: ThreadId::new("thread-1"),
        run_id: RunId::new("run-1"),
        turn_id: "turn".into(),
        cell_id: "cell-1".into(),
        call_id: 7,
        binding: Some(AppBinding {
            pid: 42,
            window_id: 7,
        }),
        target_ref: None,
        binding_hints: Default::default(),
        limits: AppLimits::default(),
        secret_requests: None,
        deadline: tokio::time::Instant::now(),
    }
}

#[test]
fn failed_open_keeps_the_directory_lock_for_the_next_attempt() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(ACTIVE)).unwrap();
    let status = Arc::new(Mutex::new(None));
    let mut held = None;
    let failure = AuditLog::open_detailed_with_status(dir.path(), status.clone(), &mut held)
        .err()
        .expect("an active path that is a directory must not open");
    assert_eq!(failure.operation, "open_active");
    assert!(
        held.is_some(),
        "a failed open hands its directory lock back"
    );
    // While the owner keeps it, no other writer can take the directory.
    let other = AuditLog::open_detailed(dir.path()).err().unwrap();
    assert_eq!(
        (other.operation, other.io_kind),
        ("lock", io::ErrorKind::WouldBlock)
    );
    // The repaired directory opens with the kept lock.
    std::fs::remove_dir(dir.path().join(ACTIVE)).unwrap();
    let log = AuditLog::open_detailed_with_status(dir.path(), status.clone(), &mut held).unwrap();
    assert!(held.is_none());
    assert!(status.lock().unwrap().is_none());
    let other = AuditLog::open_detailed(dir.path()).err().unwrap();
    assert_eq!(
        (other.operation, other.io_kind),
        ("lock", io::ErrorKind::WouldBlock)
    );
    drop(log);
}

#[cfg(unix)]
#[test]
fn a_kept_lock_on_a_replaced_lock_file_is_not_reused() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(ACTIVE)).unwrap();
    let mut held = None;
    AuditLog::open_detailed_with_status(dir.path(), Arc::new(Mutex::new(None)), &mut held)
        .err()
        .unwrap();
    assert!(held.is_some());
    std::fs::remove_file(dir.path().join("computer-audit.lock")).unwrap();
    std::fs::remove_dir(dir.path().join(ACTIVE)).unwrap();
    let log =
        AuditLog::open_detailed_with_status(dir.path(), Arc::new(Mutex::new(None)), &mut held)
            .unwrap();
    // The writer took the new lock file, so a second writer is refused there.
    let other = AuditLog::open_detailed(dir.path()).err().unwrap();
    assert_eq!(
        (other.operation, other.io_kind),
        ("lock", io::ErrorKind::WouldBlock)
    );
    drop(log);
}

/// Opens the audit log again right after the test dropped its writer. A child another test spawned while that writer
/// held the directory lock keeps a copy of the lock's open file description until it execs (see `AuditDirLock`), so
/// the lock can still read as taken for a moment: wait (bounded) for it to be released, and fail on any other error.
fn reopen_after_drop(dir: &Path) -> AuditLog {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        match AuditLog::open(dir) {
            Ok(log) => return log,
            Err(err)
                if err.kind() == io::ErrorKind::WouldBlock
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(err) => panic!("reopen after drop: {err}"),
        }
    }
}

#[test]
fn bounded_generations_keep_newest_records_and_lock_writer() {
    let dir = tempfile::tempdir().unwrap();
    let mut log = AuditLog::open(dir.path()).unwrap();
    log.max_bytes = 1024;
    assert!(AuditLog::open(dir.path()).is_err());
    for call in 0..100 {
        let mut ctx = context();
        ctx.call_id = call;
        log.append(&Record::new(&ctx, AppMethod::Click, None, false, None))
            .unwrap();
    }
    drop(log);
    let log = reopen_after_drop(dir.path());
    let files = generations(dir.path()).unwrap();
    assert_eq!(files.len(), GENERATIONS);
    let mut calls = Vec::new();
    for path in files
        .into_iter()
        .map(|(_, p)| p)
        .chain(std::iter::once(dir.path().join(ACTIVE)))
    {
        let data = std::fs::read_to_string(path).unwrap();
        assert!(data.len() <= 1024);
        for line in data.lines() {
            calls.push(
                serde_json::from_str::<serde_json::Value>(line).unwrap()["call"]
                    .as_u64()
                    .unwrap(),
            );
        }
    }
    assert!(calls[0] > 0);
    assert_eq!(calls.last(), Some(&99));
    assert!(calls.windows(2).all(|pair| pair[1] == pair[0] + 1));
    drop(log);
}

// The test binary is the child, so no real computer-use driver is involved.
#[test]
fn rotation_kill_child() {
    let Some(dir) = std::env::var_os("GOAT2_AUDIT_CHILD_DIR") else {
        return;
    };
    let mut log = AuditLog::open(Path::new(&dir)).unwrap();
    log.max_bytes = 1;
    let record = Record::new(&context(), AppMethod::Click, None, false, None);
    // Existing active data forces rotation before this oversized test record is written.
    log.max_bytes = serde_json::to_vec(&record).unwrap().len() as u64 + 1;
    log.append(&record).unwrap();
}

#[test]
fn lock_probe_child() {
    let Some(dir) = std::env::var_os("GOAT2_AUDIT_LOCK_PROBE") else {
        return;
    };
    let expected_locked = std::env::var_os("GOAT2_AUDIT_EXPECT_LOCKED").is_some();
    assert_eq!(AuditLog::open(Path::new(&dir)).is_err(), expected_locked);
}

#[test]
fn lock_excludes_other_processes_until_drop() {
    let dir = tempfile::tempdir().unwrap();
    let log = AuditLog::open(dir.path()).unwrap();
    let probe = |locked: bool| {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .arg("--exact")
            .arg("cua::audit_log::tests::lock_probe_child")
            .env("GOAT2_AUDIT_LOCK_PROBE", dir.path());
        if locked {
            command.env("GOAT2_AUDIT_EXPECT_LOCKED", "1");
        } else {
            command.env_remove("GOAT2_AUDIT_EXPECT_LOCKED");
        }
        assert!(command.status().unwrap().success());
    };
    probe(true);
    drop(log);
    probe(false);
}

#[test]
fn killed_between_rename_and_reopen_recovers_retained_records() {
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir().unwrap();
    let ready = dir.path().join("ready");
    std::fs::write(dir.path().join(ACTIVE), b"{\"prior\":true}\n").unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg("cua::audit_log::tests::rotation_kill_child")
        .arg("--nocapture")
        .env("GOAT2_AUDIT_CHILD_DIR", dir.path())
        .env("GOAT2_AUDIT_ROTATION_READY", &ready)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready.exists() && Instant::now() < deadline {
        assert!(
            child.try_wait().unwrap().is_none(),
            "child exited before rotation"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    if !ready.exists() {
        child.kill().unwrap();
        child.wait().unwrap();
        panic!("child did not reach rotation");
    }
    child.kill().unwrap();
    child.wait().unwrap();
    let log = AuditLog::open(dir.path()).unwrap();
    assert!(AuditLog::open(dir.path()).is_err());
    let files = generations(dir.path()).unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(
        std::fs::read_to_string(&files[0].1).unwrap(),
        "{\"prior\":true}\n"
    );
    log.append(&Record::new(
        &context(),
        AppMethod::Click,
        None,
        false,
        None,
    ))
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join(ACTIVE))
            .unwrap()
            .lines()
            .count(),
        1
    );
}

#[test]
fn concurrent_records_are_complete_and_private() {
    let dir = tempfile::tempdir().unwrap();
    let log = Arc::new(AuditLog::open(dir.path()).unwrap());
    std::thread::scope(|scope| {
        for _ in 0..8 {
            let log = log.clone();
            scope.spawn(move || {
                for _ in 0..25 {
                    let mut ctx = context();
                    ctx.cell_id = "https://SECRET_CANARY/path".into();
                    log.append(&Record::new(&ctx, AppMethod::TypeText, None, false, None))
                        .unwrap();
                }
            });
        }
    });
    let bytes = std::fs::read_to_string(dir.path().join("computer-audit.jsonl")).unwrap();
    assert!(!bytes.contains("SECRET_CANARY"));
    let lines: Vec<_> = bytes.lines().collect();
    assert_eq!(lines.len(), 200);
    for line in lines {
        let record: serde_json::Value = serde_json::from_str(line).unwrap();
        assert_eq!(record["outcome"], "attempted");
        assert_eq!(record["cell"], "invalid_id");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(dir.path().join("computer-audit.jsonl"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
}

#[test]
fn rejects_secret_text_in_every_identifier_and_recovers_torn_tail() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("computer-audit.jsonl");
    std::fs::write(&path, b"{\"prior\":true}\n{\"broken\":").unwrap();
    let log = AuditLog::open(dir.path()).unwrap();
    let mut ctx = context();
    ctx.thread = ThreadId::new("SECRET_CANARY");
    ctx.run_id = RunId::new("SECRET_CANARY");
    ctx.cell_id = "SECRET_CANARY".into();
    log.append(&Record::new(&ctx, AppMethod::TypeText, None, false, None))
        .unwrap();
    let text = std::fs::read_to_string(path).unwrap();
    assert!(!text.contains("SECRET_CANARY"));
    assert_eq!(text.lines().count(), 2);
    for line in text.lines() {
        serde_json::from_str::<serde_json::Value>(line).unwrap();
    }
}

fn set_fault(log: &AuditLog, fault: TestFault) {
    *log.fault.lock().unwrap() = Some(fault);
}

fn capture_logs<T>(f: impl FnOnce() -> T) -> (T, String) {
    goat2_host_testkit::keep_tracing_callsites_live();
    use std::sync::{Arc, Mutex};
    use tracing_subscriber::fmt::MakeWriter;

    #[derive(Clone)]
    struct BufWriter(Arc<Mutex<Vec<u8>>>);
    struct GuardWriter(Arc<Mutex<Vec<u8>>>);
    impl io::Write for GuardWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl<'a> MakeWriter<'a> for BufWriter {
        type Writer = GuardWriter;
        fn make_writer(&'a self) -> Self::Writer {
            GuardWriter(self.0.clone())
        }
    }

    let buf = Arc::new(Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .with_writer(BufWriter(buf.clone()))
        .finish();
    let out = tracing::subscriber::with_default(subscriber, f);
    let text = String::from_utf8_lossy(&buf.lock().unwrap()).into_owned();
    (out, text)
}

#[test]
fn partial_write_rolls_back_before_next_record() {
    let dir = tempfile::tempdir().unwrap();
    let log = AuditLog::open(dir.path()).unwrap();
    let record = Record::new(&context(), AppMethod::Click, None, false, None);
    log.append(&record).unwrap();
    set_fault(&log, TestFault::PartialWrite);
    assert!(log.append(&record).is_err());
    assert_eq!(log.error_code(), Some(AuditErrorCode::AuditWriteFailed));
    log.append(&record).unwrap();
    assert_eq!(log.error_code(), None);
    let text = std::fs::read_to_string(dir.path().join("computer-audit.jsonl")).unwrap();
    assert_eq!(text.lines().count(), 2);
    for line in text.lines() {
        serde_json::from_str::<serde_json::Value>(line).unwrap();
    }
}

#[test]
fn failed_write_after_rotation_does_not_extend_new_file() {
    let dir = tempfile::tempdir().unwrap();
    let record = Record::new(&context(), AppMethod::Click, None, false, None);
    let size = serde_json::to_vec(&record).unwrap().len() as u64 + 1;
    let log = AuditLog::open_with_limit(dir.path(), size).unwrap();
    log.append(&record).unwrap();
    set_fault(&log, TestFault::PartialWrite);
    assert!(log.append(&record).is_err());
    assert_eq!(log.error_code(), Some(AuditErrorCode::AuditWriteFailed));
    assert_eq!(std::fs::metadata(dir.path().join(ACTIVE)).unwrap().len(), 0);
    log.append(&record).unwrap();
    assert_eq!(log.error_code(), None);
    let text = std::fs::read_to_string(dir.path().join(ACTIVE)).unwrap();
    assert_eq!(text.lines().count(), 1);
    serde_json::from_str::<serde_json::Value>(text.trim()).unwrap();
    assert_eq!(generations(dir.path()).unwrap().len(), 1);
}

#[test]
fn oversized_legacy_rotates_on_open_without_losing_rows() {
    let dir = tempfile::tempdir().unwrap();
    let original = b"{\"n\":1}\n{\"n\":2}\n{\"n\":3}\n";
    std::fs::write(dir.path().join(ACTIVE), original).unwrap();
    let _log = AuditLog::open_with_limit(dir.path(), 8).unwrap();
    assert_eq!(
        std::fs::read(&generations(dir.path()).unwrap()[0].1).unwrap(),
        original
    );
    assert_eq!(std::fs::metadata(dir.path().join(ACTIVE)).unwrap().len(), 0);
}

#[cfg(unix)]
fn running_as_root() -> bool {
    // SAFETY: geteuid has no preconditions or memory side effects.
    unsafe { libc::geteuid() == 0 }
}

#[cfg(unix)]
struct ReadOnlyDirGuard(PathBuf);

#[cfg(unix)]
impl ReadOnlyDirGuard {
    fn lock(path: &Path) -> Self {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o500)).unwrap();
        Self(path.to_owned())
    }
}

#[cfg(unix)]
impl Drop for ReadOnlyDirGuard {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
    }
}

#[test]
fn generation_exhaustion_fails_closed_within_cap() {
    let dir = tempfile::tempdir().unwrap();
    let record = Record::new(&context(), AppMethod::Click, None, false, None);
    let size = serde_json::to_vec(&record).unwrap().len() as u64 + 1;
    let original = vec![b'x'; size as usize + 1];
    let mut complete = original.clone();
    complete.push(b'\n');
    std::fs::write(dir.path().join(ACTIVE), &complete).unwrap();
    std::fs::write(
        dir.path().join(format!("{PREFIX}{:020}", u64::MAX)),
        b"old\n",
    )
    .unwrap();
    let (open_res, logs) = capture_logs(|| AuditLog::open_with_limit_detailed(dir.path(), size));
    let failure = match open_res {
        Err(failure) => failure,
        Ok(_) => panic!("oversized active with u64::MAX generation must fail closed on open"),
    };
    assert_eq!(failure.code, AuditErrorCode::AuditRotationFailed);
    assert_eq!(failure.operation, "generation_exhausted");
    assert!(logs.contains("audit_rotation_failed"), "logs: {logs}");
    assert!(
        !logs.contains(&dir.path().to_string_lossy().to_string()),
        "host log must not leak directory path"
    );
    assert_eq!(std::fs::read(dir.path().join(ACTIVE)).unwrap(), complete);
}

#[test]
fn runtime_generation_exhaustion_fails_closed_within_cap() {
    let dir = tempfile::tempdir().unwrap();
    let record = Record::new(&context(), AppMethod::Click, None, false, None);
    let size = serde_json::to_vec(&record).unwrap().len() as u64 + 1;
    let log = AuditLog::open_with_limit(dir.path(), size).unwrap();
    log.append(&record).unwrap();
    let before = std::fs::read(dir.path().join(ACTIVE)).unwrap();
    std::fs::write(
        dir.path().join(format!("{PREFIX}{:020}", u64::MAX)),
        b"old\n",
    )
    .unwrap();

    let (err, logs) = capture_logs(|| log.append(&record).unwrap_err());
    assert_eq!(err.kind(), io::ErrorKind::Other);
    assert_eq!(
        log.last_failure(),
        Some(AuditFailure {
            code: AuditErrorCode::AuditRotationFailed,
            operation: "generation_exhausted",
            io_kind: io::ErrorKind::Other,
        })
    );
    assert!(logs.contains("audit_rotation_failed"), "logs: {logs}");
    assert_eq!(std::fs::read(dir.path().join(ACTIVE)).unwrap(), before);
    assert_eq!(generations(dir.path()).unwrap().len(), 1);
}

#[cfg(unix)]
#[test]
fn unwritable_directory_rotation_fails_closed_within_cap() {
    if running_as_root() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let record = Record::new(&context(), AppMethod::Click, None, false, None);
    let size = serde_json::to_vec(&record).unwrap().len() as u64 + 1;
    let log = AuditLog::open_with_limit(dir.path(), size).unwrap();
    log.append(&record).unwrap();
    let before = std::fs::read(dir.path().join(ACTIVE)).unwrap();

    let ((res1, res2), logs) = {
        let _ro = ReadOnlyDirGuard::lock(dir.path());
        capture_logs(|| (log.append(&record), log.append(&record)))
    };
    let err1 = res1.expect_err("rotation rename failure must not be swallowed");
    let err2 = res2.expect_err("repeated rotation rename failure must stay fail-closed");
    assert_eq!(err1.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(err2.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(std::fs::read(dir.path().join(ACTIVE)).unwrap(), before);
    assert_eq!(generations(dir.path()).unwrap().len(), 0);
    assert_eq!(
        log.last_failure(),
        Some(AuditFailure {
            code: AuditErrorCode::AuditRotationFailed,
            operation: "rename",
            io_kind: io::ErrorKind::PermissionDenied,
        })
    );
    let diag = log
        .diagnostic()
        .expect("diagnostic must surface rotation failure");
    assert!(diag.contains("audit_rotation_failed"), "diag: {diag}");
    assert!(diag.contains("permission denied"), "diag: {diag}");
    assert!(logs.contains("ERROR"), "logs: {logs}");
    assert!(logs.contains("audit_rotation_failed"), "logs: {logs}");
    assert!(
        !logs.contains(&dir.path().to_string_lossy().to_string()),
        "host log must not leak directory path"
    );
    // Once the directory is writable again, rotation recovers and clears the error.
    log.append(&record).unwrap();
    assert_eq!(log.error_code(), None);
    let files = generations(dir.path()).unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(std::fs::read(&files[0].1).unwrap(), before);
}

#[test]
fn obstructed_rotation_target_fails_closed_within_cap() {
    let dir = tempfile::tempdir().unwrap();
    let record = Record::new(&context(), AppMethod::Click, None, false, None);
    let size = serde_json::to_vec(&record).unwrap().len() as u64 + 1;
    let log = AuditLog::open_with_limit(dir.path(), size).unwrap();
    log.append(&record).unwrap();
    let before = std::fs::read(dir.path().join(ACTIVE)).unwrap();

    let blocker = dir.path().join(format!("{PREFIX}{:020}", 1));
    std::fs::create_dir(&blocker).unwrap();
    let ((res1, res2), logs) = capture_logs(|| (log.append(&record), log.append(&record)));
    let err1 = res1.expect_err("obstructed rotation target must fail closed");
    let err2 = res2.expect_err("repeated obstructed rotation must fail closed");
    assert_eq!(err1.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(err2.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read(dir.path().join(ACTIVE)).unwrap(), before);
    assert_eq!(
        log.last_failure(),
        Some(AuditFailure {
            code: AuditErrorCode::AuditRotationFailed,
            operation: "target_exists",
            io_kind: io::ErrorKind::AlreadyExists,
        })
    );
    assert!(
        log.diagnostic().unwrap().contains("target already exists"),
        "diag: {:?}",
        log.diagnostic()
    );
    assert!(logs.contains("audit_rotation_failed"), "logs: {logs}");
    assert_eq!(generations(dir.path()).unwrap().len(), 0);
    std::fs::remove_dir(&blocker).unwrap();

    // A dangling symlink at the rotation target must also be rejected via symlink_metadata.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(dir.path().join("missing-target"), &blocker).unwrap();
        let err = log.append(&record).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(log.last_failure().unwrap().operation, "target_exists");
        assert_eq!(std::fs::read(dir.path().join(ACTIVE)).unwrap(), before);
        std::fs::remove_file(&blocker).unwrap();
    }

    // Removing the obstruction lets rotation proceed cleanly.
    log.append(&record).unwrap();
    assert_eq!(log.error_code(), None);
    assert_eq!(generations(dir.path()).unwrap().len(), 1);
}

#[test]
fn shorter_record_does_not_clear_pending_rotation_failure() {
    let dir = tempfile::tempdir().unwrap();
    let short_record = Record::new(&context(), AppMethod::Click, None, false, None);
    let long_record = Record::new(
        &context(),
        AppMethod::GetAccessibilityTree,
        None,
        false,
        None,
    );
    let short_len = serde_json::to_vec(&short_record).unwrap().len() as u64 + 1;
    let long_len = serde_json::to_vec(&long_record).unwrap().len() as u64 + 1;
    assert!(long_len > short_len);
    // Two short records fit, but short + long requires rotation.
    let limit = short_len * 2;
    let log = AuditLog::open_with_limit(dir.path(), limit).unwrap();
    log.append(&short_record).unwrap();
    let before = std::fs::read(dir.path().join(ACTIVE)).unwrap();

    let blocker = dir.path().join(format!("{PREFIX}{:020}", 1));
    std::fs::create_dir(&blocker).unwrap();

    // Long record triggers rotation, which fails on the obstructed target.
    let err = log.append(&long_record).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(log.error_code(), Some(AuditErrorCode::AuditRotationFailed));

    // A later shorter record that would fit in remaining space must NOT bypass pending rotation
    // or clear the failure while the obstruction remains.
    let short_err = log.append(&short_record).unwrap_err();
    assert_eq!(short_err.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(log.error_code(), Some(AuditErrorCode::AuditRotationFailed));
    assert_eq!(std::fs::read(dir.path().join(ACTIVE)).unwrap(), before);

    // Removing the obstruction lets the pending rotation succeed and clears the failure.
    std::fs::remove_dir(&blocker).unwrap();
    log.append(&short_record).unwrap();
    assert_eq!(log.error_code(), None);
    assert_eq!(generations(dir.path()).unwrap().len(), 1);
    assert_eq!(
        std::fs::read(&generations(dir.path()).unwrap()[0].1).unwrap(),
        before
    );
}

#[cfg(unix)]
#[test]
fn full_directory_prune_failure_fails_closed_without_unbounded_generations() {
    if running_as_root() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let record = Record::new(&context(), AppMethod::Click, None, false, None);
    let size = serde_json::to_vec(&record).unwrap().len() as u64 + 1;
    let log = AuditLog::open_with_limit(dir.path(), size).unwrap();
    // Fill GENERATIONS archives + 1 full active file.
    for _ in 0..=GENERATIONS {
        log.append(&record).unwrap();
    }
    assert_eq!(generations(dir.path()).unwrap().len(), GENERATIONS);
    let before = std::fs::read(dir.path().join(ACTIVE)).unwrap();

    let (res, logs) = {
        let _ro = ReadOnlyDirGuard::lock(dir.path());
        capture_logs(|| log.append(&record))
    };
    let err = res.expect_err("prune/rotate failure in full directory must fail closed");
    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(std::fs::read(dir.path().join(ACTIVE)).unwrap(), before);
    assert_eq!(generations(dir.path()).unwrap().len(), GENERATIONS);
    assert_eq!(
        log.last_failure(),
        Some(AuditFailure {
            code: AuditErrorCode::AuditPruneFailed,
            operation: "pre_rotate_prune",
            io_kind: io::ErrorKind::PermissionDenied,
        })
    );
    assert!(logs.contains("audit_prune_failed"), "logs: {logs}");
    // Recovery once directory is writable again keeps generations bounded.
    log.append(&record).unwrap();
    assert_eq!(log.error_code(), None);
    assert_eq!(generations(dir.path()).unwrap().len(), GENERATIONS);
}

#[test]
fn rotation_sync_dir_failure_blocks_writes_until_synced() {
    let dir = tempfile::tempdir().unwrap();
    let record = Record::new(&context(), AppMethod::Click, None, false, None);
    let size = serde_json::to_vec(&record).unwrap().len() as u64 + 1;
    let log = AuditLog::open_with_limit(dir.path(), size).unwrap();
    log.append(&record).unwrap();

    set_fault(&log, TestFault::SyncDirFail);
    let (err, logs) = capture_logs(|| log.append(&record).unwrap_err());
    assert_eq!(err.kind(), io::ErrorKind::ReadOnlyFilesystem);
    assert_eq!(
        log.last_failure(),
        Some(AuditFailure {
            code: AuditErrorCode::AuditRotationFailed,
            operation: "sync_dir",
            io_kind: io::ErrorKind::ReadOnlyFilesystem,
        })
    );
    assert!(logs.contains("audit_rotation_failed"), "logs: {logs}");
    assert_eq!(std::fs::metadata(dir.path().join(ACTIVE)).unwrap().len(), 0);

    // If retry sync_dir also fails, writes stay blocked.
    set_fault(&log, TestFault::SyncDirFail);
    let retry_err = log.append(&record).unwrap_err();
    assert_eq!(retry_err.kind(), io::ErrorKind::ReadOnlyFilesystem);
    assert_eq!(std::fs::metadata(dir.path().join(ACTIVE)).unwrap().len(), 0);

    // Once sync_dir succeeds, pending_dir_sync clears and writing resumes.
    log.append(&record).unwrap();
    assert_eq!(log.error_code(), None);
    assert_eq!(
        std::fs::metadata(dir.path().join(ACTIVE)).unwrap().len(),
        size
    );
}

#[test]
fn full_directory_storage_full_on_create_active_restores_and_stays_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let record = Record::new(&context(), AppMethod::Click, None, false, None);
    let size = serde_json::to_vec(&record).unwrap().len() as u64 + 1;
    let log = AuditLog::open_with_limit(dir.path(), size).unwrap();
    log.append(&record).unwrap();
    let before = std::fs::read(dir.path().join(ACTIVE)).unwrap();

    set_fault(&log, TestFault::CreateActiveFull);
    let (err, logs) = capture_logs(|| log.append(&record).unwrap_err());
    assert_eq!(err.kind(), io::ErrorKind::StorageFull);
    assert_eq!(log.error_code(), Some(AuditErrorCode::AuditRotationFailed));
    assert!(
        log.diagnostic().unwrap().contains("storage full"),
        "diagnostic: {:?}",
        log.diagnostic()
    );
    assert!(logs.contains("audit_rotation_failed"), "logs: {logs}");
    assert!(logs.contains("storage full"), "logs: {logs}");
    // Existing records were restored to active and not extended past the size cap.
    assert_eq!(std::fs::read(dir.path().join(ACTIVE)).unwrap(), before);
    assert_eq!(generations(dir.path()).unwrap().len(), 0);

    // Once space is available again, the next append rotates and clears the failure.
    log.append(&record).unwrap();
    assert_eq!(log.error_code(), None);
    assert_eq!(generations(dir.path()).unwrap().len(), 1);
}

#[test]
fn full_directory_restore_failure_fails_closed_until_reopen_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let record = Record::new(&context(), AppMethod::Click, None, false, None);
    let size = serde_json::to_vec(&record).unwrap().len() as u64 + 1;
    let log = AuditLog::open_with_limit(dir.path(), size).unwrap();
    log.append(&record).unwrap();

    set_fault(&log, TestFault::CreateActiveAndRestoreFail);
    let err1 = log.append(&record).unwrap_err();
    assert_eq!(err1.kind(), io::ErrorKind::StorageFull);
    assert_eq!(log.error_code(), Some(AuditErrorCode::AuditRotationFailed));
    assert!(!dir.path().join(ACTIVE).exists());
    assert_eq!(generations(dir.path()).unwrap().len(), 1);

    // While the directory remains unwritable, reopening ACTIVE fails closed.
    #[cfg(unix)]
    if !running_as_root() {
        let err2 = {
            let _ro = ReadOnlyDirGuard::lock(dir.path());
            log.append(&record).unwrap_err()
        };
        assert_eq!(err2.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(log.error_code(), Some(AuditErrorCode::AuditOpenFailed));
        assert!(!dir.path().join(ACTIVE).exists());
    }

    // Once the directory is writable again, append reopens ACTIVE and recovers without restart.
    log.append(&record).unwrap();
    assert_eq!(log.error_code(), None);
    assert_eq!(
        std::fs::metadata(dir.path().join(ACTIVE)).unwrap().len(),
        size
    );
    assert_eq!(generations(dir.path()).unwrap().len(), 1);
}

#[test]
fn full_directory_storage_full_on_rename_stays_bounded_and_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let record = Record::new(&context(), AppMethod::Click, None, false, None);
    let size = serde_json::to_vec(&record).unwrap().len() as u64 + 1;
    let log = AuditLog::open_with_limit(dir.path(), size).unwrap();
    log.append(&record).unwrap();
    let before = std::fs::read(dir.path().join(ACTIVE)).unwrap();

    set_fault(&log, TestFault::RenameFull);
    let (err, logs) = capture_logs(|| log.append(&record).unwrap_err());
    assert_eq!(err.kind(), io::ErrorKind::StorageFull);
    assert_eq!(log.error_code(), Some(AuditErrorCode::AuditRotationFailed));
    assert!(logs.contains("audit_rotation_failed"), "logs: {logs}");
    assert!(logs.contains("storage full"), "logs: {logs}");
    assert_eq!(std::fs::read(dir.path().join(ACTIVE)).unwrap(), before);
    assert_eq!(generations(dir.path()).unwrap().len(), 0);

    log.append(&record).unwrap();
    assert_eq!(log.error_code(), None);
    assert_eq!(generations(dir.path()).unwrap().len(), 1);
}

#[test]
fn post_rotate_prune_failure_blocks_writes_until_pruned() {
    let dir = tempfile::tempdir().unwrap();
    let record = Record::new(&context(), AppMethod::Click, None, false, None);
    let size = serde_json::to_vec(&record).unwrap().len() as u64 + 1;
    let log = AuditLog::open_with_limit(dir.path(), size).unwrap();
    log.append(&record).unwrap();

    set_fault(&log, TestFault::PostRotatePruneFail);
    let (err, logs) = capture_logs(|| log.append(&record).unwrap_err());
    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(log.error_code(), Some(AuditErrorCode::AuditPruneFailed));
    assert!(logs.contains("audit_prune_failed"), "logs: {logs}");
    // Record was not written to the fresh active file because prune failed.
    assert_eq!(std::fs::metadata(dir.path().join(ACTIVE)).unwrap().len(), 0);

    // If excess generations exist and pruning still fails, writes remain blocked.
    #[cfg(unix)]
    if !running_as_root() {
        for n in 2..=(GENERATIONS as u64 + 2) {
            std::fs::write(dir.path().join(format!("{PREFIX}{n:020}")), b"extra\n").unwrap();
        }
        let retry_err = {
            let _ro = ReadOnlyDirGuard::lock(dir.path());
            log.append(&record).unwrap_err()
        };
        let active_len = std::fs::metadata(dir.path().join(ACTIVE)).unwrap().len();
        assert_eq!(retry_err.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(active_len, 0);
        assert_eq!(log.error_code(), Some(AuditErrorCode::AuditPruneFailed));
    }

    // Next append retries prune, succeeds, clears pending_prune and status, and writes.
    log.append(&record).unwrap();
    assert_eq!(log.error_code(), None);
    assert!(generations(dir.path()).unwrap().len() <= GENERATIONS);
    assert_eq!(
        std::fs::metadata(dir.path().join(ACTIVE)).unwrap().len(),
        size
    );
}

#[test]
fn initialization_failure_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("file");
    std::fs::write(&file, b"x").unwrap();
    assert!(AuditLog::open(&file).is_err());
}

#[test]
fn bundle_ids_are_bounded_and_success_is_allowed() {
    let mut record = Record::new(
        &context(),
        AppMethod::LaunchApp,
        Some(Effect::NotSent),
        true,
        None,
    );
    record.set_bundle(Some("dev.example.Sidebar-2_helper"));
    record.classify(None);
    let value = serde_json::to_value(&record).unwrap();
    assert_eq!(value["bundle"], "dev.example.Sidebar-2_helper");
    assert_eq!(value["verdict"], "allowed");

    for invalid in ["https://secret.example/path", "has spaces", "x", ""] {
        record.set_bundle(Some(invalid));
        assert!(record.bundle.is_none(), "accepted {invalid}");
    }
    record.set_bundle(Some(&"a".repeat(201)));
    assert!(record.bundle.is_none());
}

#[test]
fn accepts_real_thread_id_prefix() {
    let thread = crate::util::new_id("thr");
    let ctx = AppCallCtx {
        thread: ThreadId::new(thread.clone()),
        ..context()
    };
    let value =
        serde_json::to_value(Record::new(&ctx, AppMethod::Click, None, false, None)).unwrap();
    assert_eq!(value["thread"], thread);
}

#[test]
fn refusals_use_closed_reasons_keep_resolved_target_and_never_leak_free_form_text() {
    for (code, expected) in [
        ("plan_mode_read_only", "plan_mode_read_only"),
        ("computer_use_disabled", "computer_use_disabled"),
        (
            "computer_use_emergency_stopped",
            "computer_use_emergency_stopped",
        ),
        ("screen_locked", "screen_locked"),
        ("timeout", "timeout"),
        ("screen_paused", "screen_paused"),
        ("app_excluded", "app_excluded"),
        ("driver_refused", "driver_refused"),
        ("browser_surface_required", "browser_surface_required"),
        ("SECRET-CANARY", "other_refusal"),
    ] {
        let mut record = Record::new(
            &context(),
            AppMethod::Click,
            Some(Effect::NotSent),
            false,
            Some(7),
        );
        record.set_bundle(Some("com.apple.TextEdit"));
        record.classify(Some(&crate::screen::app_port::AppError::new(
            code,
            "SECRET-CANARY free-form error",
            Effect::NotSent,
        )));
        let json = serde_json::to_string(&record).unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["refusal"], expected);
        assert_eq!(value["window"], 7);
        assert_eq!(value["bundle"], "com.apple.TextEdit");
        assert!(!json.contains("free-form error"));
        assert!(!json.contains("SECRET-CANARY"));
    }
}

#[test]
fn confirmed_writes_recoverable_refusals_resolve_ms_and_unknown_privacy() {
    // Confirmed write logs as "completed" with separated resolve_ms.
    let mut confirmed = Record::new(
        &context(),
        AppMethod::Click,
        Some(Effect::Started),
        true,
        Some(12),
    );
    confirmed.mark_completed();
    confirmed.set_bundle(Some("com.apple.TextEdit"));
    confirmed.set_resolve_ms(Some(45));
    confirmed.classify(None);
    let val = serde_json::to_value(&confirmed).unwrap();
    assert_eq!(val["outcome"], "completed");
    assert_eq!(val["duration_ms"], 12);
    assert_eq!(val["resolve_ms"], 45);
    assert_eq!(val["window"], 7);
    assert_eq!(val["bundle"], "com.apple.TextEdit");

    // Tier 2 recoverable pass-through refusal logs "refused_recoverable" with sanitized raw_code.
    let mut recoverable = Record::new(
        &context(),
        AppMethod::Click,
        Some(Effect::NotSent),
        true,
        Some(5),
    );
    recoverable.set_bundle(Some("com.apple.TextEdit"));
    recoverable.mark_refused_recoverable("driver_refused", Some("target_obstructed"));
    let val = serde_json::to_value(&recoverable).unwrap();
    assert_eq!(val["outcome"], "refused_recoverable");
    assert_eq!(val["refusal"], "driver_refused");
    assert_eq!(val["raw_code"], "target_obstructed");
    assert_eq!(val["window"], 7);
    assert_eq!(val["bundle"], "com.apple.TextEdit");

    // PII in raw_code is sanitized to driver_refused_unknown.
    let mut tainted = Record::new(
        &context(),
        AppMethod::Click,
        Some(Effect::NotSent),
        true,
        Some(5),
    );
    tainted.mark_refused_recoverable("driver_refused", Some("SECRET_CANARY /path/to/file"));
    let raw_json = serde_json::to_string(&tainted).unwrap();
    let val: serde_json::Value = serde_json::from_str(&raw_json).unwrap();
    assert_eq!(val["raw_code"], "driver_refused_unknown");
    assert!(!raw_json.contains("SECRET_CANARY"));

    // Ok(Effect::Unknown), Err(Effect::Unknown), and Phase::Attempted suppress target identifiers
    // even when set_bundle / set_window are invoked explicitly.
    for (effect, succeeded, expected_phase) in [
        (None, false, "attempted"),
        (Some(Effect::Unknown), true, "unknown"),
        (Some(Effect::Unknown), false, "unknown"),
    ] {
        let mut suppressed = Record::new(&context(), AppMethod::Click, effect, succeeded, Some(10));
        suppressed.set_window(Some(99));
        suppressed.set_bundle(Some("com.apple.TextEdit"));
        let val = serde_json::to_value(&suppressed).unwrap();
        assert_eq!(val["outcome"], expected_phase);
        assert!(
            val["window"].is_null(),
            "set_window must no-op on {expected_phase}"
        );
        assert!(
            val["bundle"].is_null(),
            "set_bundle must no-op on {expected_phase}"
        );
    }
}

#[test]
fn destructive_and_webapp_refusal_details_are_audited() {
    use crate::screen::app_port::{AppError, SafeRefusalCode};
    for (code, detail) in [
        ("permission_denied", "destructive_shortcut_requires_flag"),
        ("unsupported", "webapp_shim_unsupported"),
    ] {
        let error = AppError::new(code, "refused", Effect::NotSent)
            .with_detail(SafeRefusalCode::parse(detail).unwrap());
        let mut record = Record::new(
            &context(),
            AppMethod::PressKey,
            Some(Effect::NotSent),
            false,
            None,
        );
        record.classify(Some(&error));
        assert_eq!(serde_json::to_value(record).unwrap()["refusal"], detail);
    }
}
