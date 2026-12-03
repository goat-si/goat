//! Secret-safe, append-only audit of app-engine calls.
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::screen::app_port::{AppCallCtx, AppMethod, Effect};
use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Attempted,
    Completed,
    NotSent,
    Started,
    Unknown,
}

#[derive(Serialize)]
pub struct Record {
    schema: u8,
    time: String,
    thread: String,
    run: String,
    cell: String,
    call: u64,
    action: AppMethod,
    outcome: Phase,
    duration_ms: Option<u64>,
    window: Option<u64>,
    bundle: Option<String>,
    verdict: Option<Verdict>,
    permission: Option<Permission>,
    refusal: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Allowed,
    Denied,
    ApprovalRequired,
    Excluded,
}
#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Missing,
    Declined,
}

// Only host-issued UUID-shaped identifiers are retained. Other text never enters the log.
fn id(s: &str) -> String {
    let suffix = s.rsplit_once('_').map_or(s, |(_, tail)| tail);
    let prefix = s.strip_suffix(suffix).unwrap_or("");
    let valid_prefix = matches!(prefix, "" | "thr_" | "thread_" | "run_" | "cell_");
    if valid_prefix
        && uuid::Uuid::parse_str(suffix).is_ok()
        && (suffix.len() == 32 || suffix.len() == 36)
    {
        s.to_owned()
    } else {
        "invalid_id".into()
    }
}

impl Record {
    pub fn new(
        ctx: &AppCallCtx,
        method: AppMethod,
        effect: Option<Effect>,
        succeeded: bool,
        duration_ms: Option<u64>,
    ) -> Self {
        Self {
            schema: 1,
            time: crate::util::now_rfc3339(),
            thread: id(ctx.thread.as_str()),
            run: id(ctx.run_id.as_str()),
            cell: id(&ctx.cell_id),
            call: ctx.call_id,
            action: method,
            outcome: match effect {
                None => Phase::Attempted,
                Some(Effect::NotSent) if succeeded => Phase::Completed,
                Some(Effect::NotSent) => Phase::NotSent,
                Some(Effect::Started) => Phase::Started,
                Some(Effect::Unknown) => Phase::Unknown,
            },
            duration_ms: duration_ms.map(|n| n.min(86_400_000)),
            // Attempts and refused/unknown outcomes never retain target identifiers. Only a
            // successful terminal record may name the bound window, and only through set_bundle.
            window: succeeded
                .then(|| ctx.binding.map(|b| b.window_id))
                .flatten(),
            bundle: None,
            verdict: None,
            permission: None,
            refusal: None,
        }
    }

    // Only host-resolved bundle identifiers are eligible. Paths, URLs, labels and arbitrary
    // free-form text are omitted rather than copied.
    pub fn set_bundle(&mut self, bundle: Option<&str>) {
        self.bundle = bundle
            .filter(|bundle| {
                (3..=200).contains(&bundle.len())
                    && bundle
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
            })
            .map(str::to_owned);
    }

    pub fn classify(&mut self, error: Option<&crate::screen::app_port::AppError>) {
        match error {
            None => self.verdict = Some(Verdict::Allowed),
            Some(error) => {
                self.refusal = Some(match error.code() {
                    "plan_mode_read_only"
                    | "computer_use_disabled"
                    | "computer_use_emergency_stopped"
                    | "screen_locked"
                    | "timeout"
                    | "screen_paused"
                    | "app_denied"
                    | "app_needs_approval"
                    | "app_excluded"
                    | "app_busy"
                    | "computer_use_permission_missing"
                    | "computer_use_permission_declined"
                    | "computer_use_driver_missing"
                    | "computer_use_helper_unreachable"
                    | "computer_use_identity_unverified"
                    | "computer_use_unavailable"
                    | "driver_stop_unconfirmed"
                    | "computer_audit_unavailable"
                    | "computer_audit_outcome_unknown"
                    | "stale_reference"
                    | "target_missing"
                    | "target_closed"
                    | "invalid_argument"
                    | "permission_denied"
                    | "secure_input"
                    | "private_window"
                    | "unsupported"
                    | "unknown_outcome" => error.code().to_owned(),
                    _ => "other_refusal".to_owned(),
                });
                match error.code() {
                    "app_denied" => self.verdict = Some(Verdict::Denied),
                    "app_needs_approval" => self.verdict = Some(Verdict::ApprovalRequired),
                    "app_excluded" => self.verdict = Some(Verdict::Excluded),
                    "computer_use_permission_missing" => {
                        self.permission = Some(Permission::Missing)
                    }
                    "computer_use_permission_declined" => {
                        self.permission = Some(Permission::Declined)
                    }
                    _ => {}
                }
            }
        }
    }
}

// Four 8 MiB generations plus the active file bound normal storage to 40 MiB.
// Retention is volume based: a busy installation can expire records sooner than 30 days.
const MAX_BYTES: u64 = 8 * 1024 * 1024;
const GENERATIONS: usize = 4;
const ACTIVE: &str = "computer-audit.jsonl";
const PREFIX: &str = "computer-audit.jsonl.";

pub struct AuditLog {
    file: Mutex<Option<File>>,
    dir: PathBuf,
    // The separate stable inode stays locked across renames and until the writer is dropped.
    _lock: File,
    max_bytes: u64,
    #[cfg(test)]
    fail_partial: std::sync::atomic::AtomicBool,
}

fn open_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).append(true).read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        File::open(dir)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

fn generations(dir: &Path) -> io::Result<Vec<(u64, PathBuf)>> {
    let mut result = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(suffix) = name.strip_prefix(PREFIX) else {
            continue;
        };
        if suffix.len() == 20 && suffix.bytes().all(|b| b.is_ascii_digit()) {
            let number = suffix.parse::<u64>().map_err(io::Error::other)?;
            result.push((number, entry.path()));
        }
    }
    result.sort_by_key(|(number, _)| *number);
    Ok(result)
}

fn prune(dir: &Path) -> io::Result<()> {
    let entries = generations(dir)?;
    let excess = entries.len().saturating_sub(GENERATIONS);
    for (_, path) in entries.into_iter().take(excess) {
        std::fs::remove_file(path)?;
        sync_dir(dir)?;
    }
    Ok(())
}

fn rotate_files(dir: &Path, guard: &mut Option<File>) -> io::Result<()> {
    let Some(next) = generations(dir)
        .ok()
        .and_then(|entries| entries.last().map_or(Some(1), |(n, _)| n.checked_add(1)))
    else {
        return Ok(());
    };
    let active = dir.join(ACTIVE);
    let archive = dir.join(format!("{PREFIX}{next:020}"));
    drop(guard.take());
    if std::fs::rename(&active, &archive).is_err() {
        *guard = Some(recover(open_file(&active)?)?);
        return Ok(());
    }
    let _ = sync_dir(dir);
    #[cfg(test)]
    rotation_test_handshake();
    match open_file(&active).and_then(recover) {
        Ok(file) => {
            *guard = Some(file);
            // Maintenance failure must not disable the live writer.
            let _ = sync_dir(dir);
            let _ = prune(dir);
            Ok(())
        }
        Err(error) => {
            // Restore the old name before resuming writes. If restoration fails, fail closed.
            std::fs::rename(&archive, &active)?;
            *guard = Some(recover(open_file(&active)?)?);
            let _ = error;
            Ok(())
        }
    }
}

impl AuditLog {
    pub fn open(dir: &Path) -> io::Result<Self> {
        Self::open_with_limit(dir, MAX_BYTES)
    }

    fn open_with_limit(dir: &Path, max_bytes: u64) -> io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true).mode(0o700).create(dir)?;
        }
        #[cfg(not(unix))]
        std::fs::create_dir_all(dir)?;
        let lock = open_file(&dir.join("computer-audit.lock"))?;
        lock.try_lock().map_err(io::Error::other)?;
        prune(dir)?;
        let file = recover(open_file(&dir.join(ACTIVE))?)?;
        sync_dir(dir)?;
        let oversized = file.metadata()?.len() > max_bytes;
        let mut guard = Some(file);
        if oversized {
            // A failed maintenance rotation must not prevent audit writes.
            rotate_files(dir, &mut guard)?;
        }
        let file = guard.ok_or_else(|| io::Error::other("audit unavailable"))?;
        Ok(Self {
            file: Mutex::new(Some(file)),
            dir: dir.to_owned(),
            _lock: lock,
            max_bytes,
            #[cfg(test)]
            fail_partial: false.into(),
        })
    }

    fn rotate(&self, guard: &mut Option<File>) -> io::Result<()> {
        rotate_files(&self.dir, guard)
    }

    pub fn append(&self, record: &Record) -> io::Result<()> {
        let mut bytes = serde_json::to_vec(record).map_err(io::Error::other)?;
        bytes.push(b'\n');
        if bytes.len() as u64 > self.max_bytes {
            return Err(io::Error::other("audit record exceeds generation limit"));
        }
        let mut guard = self
            .file
            .lock()
            .map_err(|_| io::Error::other("audit lock poisoned"))?;
        let offset = guard
            .as_ref()
            .ok_or_else(|| io::Error::other("audit unavailable"))?
            .metadata()?
            .len();
        if offset > 0 && offset.saturating_add(bytes.len() as u64) > self.max_bytes {
            self.rotate(&mut guard)?;
        }
        let file = guard
            .as_mut()
            .ok_or_else(|| io::Error::other("audit unavailable"))?;
        let offset = file.metadata()?.len();
        #[cfg(test)]
        let write = if self
            .fail_partial
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            file.write_all(&bytes[..bytes.len() / 2])
                .and_then(|()| Err(io::Error::other("injected partial write")))
        } else {
            file.write_all(&bytes).and_then(|()| file.sync_all())
        };
        #[cfg(not(test))]
        let write = file.write_all(&bytes).and_then(|()| file.sync_all());
        if let Err(error) = write {
            if file.set_len(offset).and_then(|()| file.sync_all()).is_err() {
                *guard = None;
            }
            return Err(error);
        }
        Ok(())
    }
}

#[cfg(test)]
fn rotation_test_handshake() {
    if let Some(path) = std::env::var_os("GOAT2_AUDIT_ROTATION_READY") {
        std::fs::write(path, b"ready").unwrap();
        loop {
            std::thread::park();
        }
    }
}

// A crash may have left an incomplete final row. Keep complete preceding records.
fn recover(mut file: File) -> io::Result<File> {
    let len = file.metadata()?.len();
    if len > 0 {
        file.seek(SeekFrom::End(-1))?;
        let mut byte = [0];
        file.read_exact(&mut byte)?;
        if byte[0] != b'\n' {
            let mut pos = len;
            while pos > 0 {
                pos -= 1;
                file.seek(SeekFrom::Start(pos))?;
                file.read_exact(&mut byte)?;
                if byte[0] == b'\n' {
                    pos += 1;
                    break;
                }
            }
            file.set_len(pos)?;
            file.sync_all()?;
        }
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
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
            deadline: tokio::time::Instant::now(),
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
        let log = AuditLog::open(dir.path()).unwrap();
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

    #[test]
    fn partial_write_rolls_back_before_next_record() {
        let dir = tempfile::tempdir().unwrap();
        let log = AuditLog::open(dir.path()).unwrap();
        let record = Record::new(&context(), AppMethod::Click, None, false, None);
        log.append(&record).unwrap();
        log.fail_partial
            .store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(log.append(&record).is_err());
        log.append(&record).unwrap();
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
        log.fail_partial
            .store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(log.append(&record).is_err());
        assert_eq!(std::fs::metadata(dir.path().join(ACTIVE)).unwrap().len(), 0);
        log.append(&record).unwrap();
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

    #[test]
    fn rotation_failure_keeps_existing_writer_usable() {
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
        let log = AuditLog::open_with_limit(dir.path(), size).unwrap();
        log.append(&record).unwrap();
        let bytes = std::fs::read(dir.path().join(ACTIVE)).unwrap();
        assert!(bytes.starts_with(&complete));
        assert_eq!(bytes.len() as u64, complete.len() as u64 + size);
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
        let mut record = Record::new(&context(), AppMethod::LaunchApp, None, true, None);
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
    fn refusals_use_closed_reasons_and_never_keep_target_identifiers() {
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
            ("SECRET-CANARY", "other_refusal"),
        ] {
            let mut record = Record::new(
                &context(),
                AppMethod::Click,
                Some(Effect::NotSent),
                false,
                Some(7),
            );
            record.classify(Some(&crate::screen::app_port::AppError::new(
                code,
                "SECRET-CANARY free-form error",
                Effect::NotSent,
            )));
            let json = serde_json::to_string(&record).unwrap();
            let value: serde_json::Value = serde_json::from_str(&json).unwrap();
            assert_eq!(value["refusal"], expected);
            assert!(value["window"].is_null());
            assert!(value["bundle"].is_null());
            assert!(!json.contains("free-form error"));
        }
    }
}
