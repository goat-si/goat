//! Stream redaction/spooling, monitor coalescing, and process-group/job supervision for
//! host-managed background processes.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use goat2_engine_api::now_rfc3339;
use goat2_host_kit::process_bg::{
    BgProcessStatus, CompletionWake, MAX_LINE_BUFFER_BYTES, MAX_LOG_FILE_BYTES,
    MAX_MONITOR_LINE_BYTES, MAX_MONITOR_LINES_PER_WAKE, MAX_MONITOR_WAKES_PER_PROCESS,
    MONITOR_COALESCE_MS, MonitorMatcher, ProcessWakeMode, format_completion_wake,
    format_monitor_wake,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};

#[cfg(unix)]
use super::STOP_GRACE;
use super::{BgProcessWakeSink, PlatformJob, ProcessEntry, head_utf8_bytes, lock_or_recover};

async fn emit_already_redacted(
    redacted: &str,
    entry: &Arc<ProcessEntry>,
    spool: &Option<Arc<tokio::sync::Mutex<(tokio::fs::File, u64)>>>,
    monitor_tx: &Option<mpsc::Sender<String>>,
    matcher: &MonitorMatcher,
) {
    if redacted.is_empty() {
        return;
    }
    record_bytes(entry, spool, redacted.as_bytes()).await;
    if let Some(tx) = monitor_tx {
        let trimmed = redacted.trim_end_matches(['\r', '\n']);
        if matcher.matches(trimmed) {
            let bounded = head_utf8_bytes(trimmed, MAX_MONITOR_LINE_BYTES);
            let _ = tx.try_send(bounded);
        }
    }
}

async fn flush_redacted_segment(
    raw: &[u8],
    entry: &Arc<ProcessEntry>,
    spool: &Option<Arc<tokio::sync::Mutex<(tokio::fs::File, u64)>>>,
    monitor_tx: &Option<mpsc::Sender<String>>,
    matcher: &MonitorMatcher,
) {
    if raw.is_empty() {
        return;
    }
    let text = String::from_utf8_lossy(raw);
    let redacted = goat2_secret_redaction::redact_text(&text);
    emit_already_redacted(&redacted, entry, spool, monitor_tx, matcher).await;
}

fn find_redacted_tail_split(redacted: &str) -> usize {
    const TAIL_OVERLAP: usize = 256;
    if redacted.len() <= TAIL_OVERLAP {
        return redacted.len();
    }
    let mut split = redacted.len() - TAIL_OVERLAP;
    while split > 0 && !redacted.is_char_boundary(split) {
        split -= 1;
    }
    if split == 0 {
        let mut next = redacted.len() - TAIL_OVERLAP;
        while next < redacted.len() && !redacted.is_char_boundary(next) {
            next += 1;
        }
        next
    } else {
        split
    }
}

pub(super) async fn pump_stream<R: tokio::io::AsyncRead + Unpin>(
    mut reader: R,
    entry: Arc<ProcessEntry>,
    spool: Option<Arc<tokio::sync::Mutex<(tokio::fs::File, u64)>>>,
    monitor_tx: Option<mpsc::Sender<String>>,
    matcher: Arc<MonitorMatcher>,
) {
    let mut pending = Vec::with_capacity(8192);
    let mut chunk = [0u8; 8192];
    loop {
        match reader.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                pending.extend_from_slice(&chunk[..n]);
                let mut cursor = 0usize;
                while let Some(rel) = pending[cursor..].iter().position(|&b| b == b'\n') {
                    let line_end = cursor + rel + 1;
                    flush_redacted_segment(
                        &pending[cursor..line_end],
                        &entry,
                        &spool,
                        &monitor_tx,
                        &matcher,
                    )
                    .await;
                    cursor = line_end;
                }
                if cursor == pending.len() {
                    pending.clear();
                    if pending.capacity() > 32 * 1024 {
                        pending.shrink_to(8192);
                    }
                } else if cursor > 0 {
                    pending.drain(..cursor);
                }
                if pending.len() >= MAX_LINE_BUFFER_BYTES {
                    // Redact the full buffered window BEFORE splitting so a secret straddling the
                    // split boundary is caught in full, while keeping a 256-byte tail for secrets
                    // straddling into the next read chunk.
                    let full_text = String::from_utf8_lossy(&pending);
                    let redacted = goat2_secret_redaction::redact_text(&full_text);
                    let split = find_redacted_tail_split(&redacted);
                    emit_already_redacted(
                        &redacted[..split],
                        &entry,
                        &spool,
                        &monitor_tx,
                        &matcher,
                    )
                    .await;
                    pending.clear();
                    pending.extend_from_slice(&redacted.as_bytes()[split..]);
                }
            }
        }
    }
    if !pending.is_empty() {
        flush_redacted_segment(&pending, &entry, &spool, &monitor_tx, &matcher).await;
    }
}

async fn record_bytes(
    entry: &Arc<ProcessEntry>,
    spool: &Option<Arc<tokio::sync::Mutex<(tokio::fs::File, u64)>>>,
    bytes: &[u8],
) {
    {
        let mut state = lock_or_recover(&entry.state);
        state.buffer.push(bytes);
    }
    if let Some(spool) = spool {
        let mut guard = spool.lock().await;
        if guard.1 < MAX_LOG_FILE_BYTES {
            let remaining = (MAX_LOG_FILE_BYTES - guard.1) as usize;
            let to_write = remaining.min(bytes.len());
            if to_write > 0
                && guard.0.write_all(&bytes[..to_write]).await.is_ok()
                && guard.0.flush().await.is_ok()
            {
                guard.1 = guard.1.saturating_add(to_write as u64);
            }
        }
    }
}

pub(super) async fn run_monitor_coalescer(
    sink: Arc<dyn BgProcessWakeSink>,
    entry: Arc<ProcessEntry>,
    mut rx: mpsc::Receiver<String>,
    wake_mode: ProcessWakeMode,
) {
    let mut seq = 0usize;
    while let Some(first) = rx.recv().await {
        if entry.stopped_flag.load(Ordering::SeqCst) {
            break;
        }
        let mut batch = vec![goat2_secret_redaction::redact_text(&first)];
        let deadline = tokio::time::Instant::now() + Duration::from_millis(MONITOR_COALESCE_MS);
        while batch.len() < MAX_MONITOR_LINES_PER_WAKE {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            match tokio::time::timeout(remaining, rx.recv()).await {
                Ok(Some(line)) => batch.push(goat2_secret_redaction::redact_text(&line)),
                Ok(None) => break,
                Err(_) => break,
            }
        }
        if entry.stopped_flag.load(Ordering::SeqCst) {
            break;
        }
        seq += 1;
        let capped = seq >= MAX_MONITOR_WAKES_PER_PROCESS;
        {
            let mut state = lock_or_recover(&entry.state);
            state.monitor_wakes = seq;
        }
        let text = format_monitor_wake(&entry.process_id, &entry.label, seq, &batch, capped);
        let key = format!("bgproc:{}:ev:{seq}", entry.process_id);
        let _ = sink
            .deliver_wake(entry.thread_id.clone(), key, text, wake_mode)
            .await;
        if capped {
            while rx.recv().await.is_some() {}
            break;
        }
    }
}

pub(super) struct SuperviseArgs {
    pub(super) sink: Arc<dyn BgProcessWakeSink>,
    pub(super) entry: Arc<ProcessEntry>,
    pub(super) child: tokio::process::Child,
    pub(super) child_pid: Option<u32>,
    pub(super) platform_job: Option<PlatformJob>,
    pub(super) timeout: Duration,
    pub(super) stop_rx: oneshot::Receiver<()>,
    pub(super) stdout_task: Option<tokio::task::JoinHandle<()>>,
    pub(super) stderr_task: Option<tokio::task::JoinHandle<()>>,
    pub(super) monitor_handle: Option<tokio::task::JoinHandle<()>>,
    pub(super) wake_mode: ProcessWakeMode,
}

/// Waits a moment for a process's last output. On Windows it then ends the task that reads it: the
/// task holds the log open, and an open file keeps a deleted thread's folder there (#7234). Elsewhere
/// a process that left the group may go on writing, and is not cut off.
pub(super) async fn end_output(task: Option<tokio::task::JoinHandle<()>>) {
    let Some(mut task) = task else { return };
    let ended = tokio::time::timeout(Duration::from_secs(2), &mut task).await;
    if ended.is_err() && cfg!(windows) {
        task.abort();
        let _ = task.await;
    }
}

pub(super) async fn supervise_process(args: SuperviseArgs) {
    let SuperviseArgs {
        sink,
        entry,
        mut child,
        child_pid,
        mut platform_job,
        timeout,
        mut stop_rx,
        stdout_task,
        stderr_task,
        monitor_handle,
        wake_mode,
    } = args;
    let sleep = tokio::time::sleep(timeout);
    tokio::pin!(sleep);

    let (status, exit_code) = tokio::select! {
        res = child.wait() => {
            // Reap any orphaned descendants in the process group that outlived the shell so
            // completed entries never leave unsupervised background children behind.
            #[cfg(unix)]
            reap_remaining_unix_group(child_pid).await;
            match res {
                Ok(exit) => {
                    let code = exit.code();
                    let st = if exit.success() {
                        BgProcessStatus::Completed
                    } else {
                        BgProcessStatus::Failed
                    };
                    (st, code)
                }
                Err(_) => (BgProcessStatus::Failed, None),
            }
        }
        _ = &mut sleep => {
            terminate_child_gracefully(&entry, &mut child, child_pid, &mut platform_job).await;
            (BgProcessStatus::TimedOut, None)
        }
        _ = &mut stop_rx => {
            terminate_child_gracefully(&entry, &mut child, child_pid, &mut platform_job).await;
            (BgProcessStatus::Stopped, None)
        }
    };
    let _ = platform_job.take();

    end_output(stdout_task).await;
    end_output(stderr_task).await;
    if let Some(mut t) = monitor_handle
        && tokio::time::timeout(Duration::from_secs(2), &mut t)
            .await
            .is_err()
    {
        t.abort();
        let _ = t.await;
    }

    lock_or_recover(&entry.stop_tx).take();
    if let Some(mut res) = lock_or_recover(&entry.pid_reservation).take() {
        res.release();
    }

    let (rendered_redacted, omitted_bytes, duration_ms) = {
        let mut state = lock_or_recover(&entry.state);
        let now_inst = Instant::now();
        state.status = if entry.stopped_flag.load(Ordering::SeqCst) {
            BgProcessStatus::Stopped
        } else {
            status
        };
        state.exit_code = exit_code;
        state.ended_at = Some(now_rfc3339());
        state.ended_instant = Some(now_inst);
        let dur = now_inst
            .saturating_duration_since(entry.started_instant)
            .as_millis() as u64;
        let redacted = goat2_secret_redaction::redact_text(&state.buffer.render());
        (redacted, state.buffer.omitted_bytes(), dur)
    };

    entry.exited.notify_waiters();
    sink.notify_changed(&entry.thread_id);

    // Deterministic handshake with any active `waitMs` inline waiter (zero yield_now race).
    loop {
        let waiter_done = entry.inline_waiter_done.notified();
        tokio::pin!(waiter_done);
        waiter_done.as_mut().enable();
        if !lock_or_recover(&entry.state).inline_waiter_active {
            break;
        }
        waiter_done.await;
    }

    let (still_should_wake, final_status) = {
        let state = lock_or_recover(&entry.state);
        let wake = !state.inline_claimed
            && !state.suppress_wake
            && !entry.stopped_flag.load(Ordering::SeqCst);
        (wake, state.status)
    };

    if still_should_wake {
        let log_str = entry.log_path.as_ref().map(|p| p.display().to_string());
        let text = format_completion_wake(&CompletionWake {
            process_id: &entry.process_id,
            label: &entry.label,
            status: final_status,
            exit_code,
            duration_ms,
            redacted_output: &rendered_redacted,
            omitted_bytes,
            log_path: log_str.as_deref(),
        });
        let key = format!("bgproc:{}:done", entry.process_id);
        if let Err(err) = sink
            .deliver_wake(entry.thread_id.clone(), key, text, wake_mode)
            .await
        {
            tracing::warn!(
                thread = %entry.thread_id,
                process = %entry.process_id,
                %err,
                "failed to deliver background process completion wake"
            );
        }
    }
}

#[cfg(unix)]
fn process_group_alive(pgid: i32) -> bool {
    let rc = unsafe { libc::kill(-pgid, 0) };
    if rc == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

#[cfg(unix)]
async fn reap_remaining_unix_group(pid: Option<u32>) {
    let Some(p) = pid else { return };
    let Ok(pgid) = i32::try_from(p) else { return };
    if pgid <= 0 || !process_group_alive(pgid) {
        return;
    }
    unsafe {
        libc::kill(-pgid, libc::SIGTERM);
    }
    let deadline = tokio::time::Instant::now() + STOP_GRACE;
    while process_group_alive(pgid) && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    if !process_group_alive(pgid) {
        return;
    }
    unsafe {
        libc::kill(-pgid, libc::SIGKILL);
    }
    let kill_deadline = tokio::time::Instant::now() + Duration::from_millis(500);
    while process_group_alive(pgid) && tokio::time::Instant::now() < kill_deadline {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[cfg(unix)]
fn pid_safe_to_signal_after_wake(entry: &ProcessEntry) -> bool {
    let current_epoch = goat2_host_kit::sleep_monitor::global_sleep_event_bus().wake_epoch();
    let mut guard = lock_or_recover(&entry.pid_reservation);
    let Some(res) = guard.as_mut() else {
        return true;
    };
    if res.verified_wake_epoch() == current_epoch {
        return true;
    }
    match res.verify_before_wake(
        current_epoch,
        goat2_host_kit::pid_wake_guard::probe_live_process_identity,
    ) {
        Ok(()) => true,
        Err(err) => {
            tracing::warn!(
                process = %entry.process_id,
                pid = res.pid(),
                %err,
                "refusing to signal process group after system sleep/wake due to failed PID identity check"
            );
            false
        }
    }
}

async fn terminate_child_gracefully(
    entry: &ProcessEntry,
    child: &mut tokio::process::Child,
    pid: Option<u32>,
    platform_job: &mut Option<PlatformJob>,
) {
    #[cfg(unix)]
    if let Some(p) = pid
        && let Ok(pgid) = i32::try_from(p)
        && pgid > 0
    {
        if !pid_safe_to_signal_after_wake(entry) {
            // Fail closed: NEVER fall through to `child.start_kill()` when post-wake PID identity
            // verification failed, so a recycled PID is never signaled.
            let _ = child.try_wait();
            return;
        }
        unsafe {
            libc::kill(-pgid, libc::SIGTERM);
        }
        let deadline = tokio::time::Instant::now() + STOP_GRACE;
        let _ = tokio::time::timeout_at(deadline, child.wait()).await;
        while process_group_alive(pgid) && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        if !process_group_alive(pgid) {
            return;
        }
        unsafe {
            libc::kill(-pgid, libc::SIGKILL);
        }
        let _ = child.start_kill();
        let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
        let kill_deadline = tokio::time::Instant::now() + Duration::from_millis(500);
        while process_group_alive(pgid) && tokio::time::Instant::now() < kill_deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        return;
    }
    #[cfg(windows)]
    {
        let _ = (entry, pid);
        // Dropping the kill-on-close JobObject atomically terminates the shell and all descendants.
        let _ = platform_job.take();
    }
    #[cfg(not(windows))]
    let _ = platform_job;
    let _ = child.start_kill();
    let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
}

#[cfg(all(test, unix))]
mod wake_guard_tests {
    use super::*;
    use crate::bg_process::ProcessState;
    use goat2_contracts::ThreadId;
    use goat2_host_kit::pid_wake_guard::PidWakeReservation;
    use goat2_host_kit::process_bg::{BgProcessStatus, HeadTailBuffer, ProcessMode};
    use goat2_host_kit::sleep_monitor::{SystemSleepEvent, global_sleep_event_bus};
    use std::sync::Mutex;
    use std::sync::atomic::AtomicBool;
    use tokio::sync::Notify;

    #[tokio::test]
    async fn terminate_child_gracefully_fails_closed_without_start_kill_on_wake_pid_mismatch() {
        let mut child = tokio::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .expect("spawn sleep child");
        let pid = child.id().expect("child pid");

        let bus = global_sleep_event_bus();
        let reserved_epoch = bus.wake_epoch();
        // Reserve with a deliberately mismatched start identity so post-wake verification fails
        // as if the PID had been recycled during system sleep.
        let reservation =
            PidWakeReservation::reserve(pid, "proc-start:0", reserved_epoch).expect("reserve pid");
        let entry = ProcessEntry {
            process_id: "bg-wake-test".into(),
            thread_id: ThreadId::new("thr-wake-test"),
            label: "sleep".into(),
            cwd: "/tmp".into(),
            mode: ProcessMode::Completion,
            started_at: "2026-01-01T00:00:00Z".into(),
            started_instant: Instant::now(),
            log_path: None,
            state: Mutex::new(ProcessState {
                status: BgProcessStatus::Running,
                exit_code: None,
                ended_at: None,
                ended_instant: None,
                buffer: HeadTailBuffer::default(),
                monitor_wakes: 0,
                inline_waiter_active: false,
                inline_claimed: false,
                suppress_wake: true,
            }),
            exited: Notify::new(),
            inline_waiter_done: Notify::new(),
            stop_tx: Mutex::new(None),
            stopped_flag: AtomicBool::new(false),
            pid_reservation: Mutex::new(Some(reservation)),
        };

        // Advance system wake epoch so `pid_safe_to_signal_after_wake` must re-verify PID identity.
        bus.publish(SystemSleepEvent::WillSleep);
        bus.publish(SystemSleepEvent::DidWake {
            sleep_duration: None,
        });

        let mut job = None;
        terminate_child_gracefully(&entry, &mut child, Some(pid), &mut job).await;

        // Child MUST still be alive (no SIGTERM, no SIGKILL, and NO fallthrough to child.start_kill()).
        assert!(
            child.try_wait().expect("try_wait").is_none(),
            "terminate_child_gracefully must NOT signal a PID whose wake identity check failed"
        );

        // Clean up our test child explicitly.
        let _ = child.kill().await;
    }
}
