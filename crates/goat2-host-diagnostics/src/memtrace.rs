//! Opt-in RSS trace. Off unless `GOAT2_MEMTRACE` is `1`, `true`, or `on`.
//! When it is off, nothing reads RSS, nothing spawns a thread, and nothing creates a file.
//!
//! Security & loop hygiene:
//! - Opens `memtrace.ndjson` with `O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK` on Unix and verifies
//!   `S_IFREG` + `st_nlink == 1` via `fstat`, rejecting symlinks, FIFOs, devices, and hardlinks.
//! - Redacts optional structured event labels/details through `goat2_secret_redaction`.
//! - Uses an adaptive `Condvar::wait_timeout` cadence (`5s -> 15s -> 30s -> 60s` when RSS is
//!   comfortably below threshold, snapping back to `5s` near or over threshold) and supports
//!   clean shutdown via [`MemtraceHandle::stop`].

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const MEMTRACE_ENV: &str = "GOAT2_MEMTRACE";
pub const MEMTRACE_RSS_THRESHOLD_BYTES: u64 = 1024 * 1024 * 1024;
pub const MEMTRACE_FILE: &str = "memtrace.ndjson";
const MEMTRACE_MAX_BYTES: u64 = 1024 * 1024;
const SAMPLE_GAP: Duration = Duration::from_secs(60);
const GROWTH_BYTES: u64 = 64 * 1024 * 1024;
const MAX_DETAIL_BYTES: usize = 256;

/// Base poll interval when RSS is over or near threshold (`>= 75%`).
pub const MEMTRACE_POLL_MIN: Duration = Duration::from_secs(5);
/// Maximum adaptive poll interval when RSS is quietly below threshold.
pub const MEMTRACE_POLL_MAX: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TraceStep {
    Quiet,
    Write,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct TraceState {
    pub was_over: bool,
    pub last_write: Option<SystemTime>,
    pub last_rss: u64,
}

pub fn enabled(value: Option<&OsStr>) -> bool {
    let Some(value) = value else {
        return false;
    };
    let Some(text) = value.to_str() else {
        return false;
    };
    matches!(text, "1" | "true" | "on")
}

/// Computes the next adaptive poll interval based on observed RSS and current threshold state.
/// Stays responsive (`5s`) while near (`>= 75%`) or above threshold; backs off (`15s -> 30s -> 60s`)
/// when RSS is quietly low.
pub fn next_poll_interval(rss: Option<u64>, was_over: bool, current: Duration) -> Duration {
    let near_threshold = (MEMTRACE_RSS_THRESHOLD_BYTES / 4).saturating_mul(3);
    if was_over || rss.is_some_and(|v| v >= near_threshold) {
        return MEMTRACE_POLL_MIN;
    }
    match current.as_secs() {
        0..=5 => Duration::from_secs(15),
        6..=15 => Duration::from_secs(30),
        _ => MEMTRACE_POLL_MAX,
    }
}

/// Whether this sample should be written. Pure: no file and no RSS read.
pub fn step(state: &mut TraceState, rss: u64, now: SystemTime) -> TraceStep {
    let over = rss >= MEMTRACE_RSS_THRESHOLD_BYTES;
    let crossed_up = over && !state.was_over;
    let crossed_down = !over && state.was_over;
    let grew = over && rss.saturating_sub(state.last_rss) >= GROWTH_BYTES;
    let due = over
        && state
            .last_write
            .is_none_or(|then| now.duration_since(then).unwrap_or(Duration::ZERO) >= SAMPLE_GAP);
    state.was_over = over;
    if crossed_up || crossed_down || grew || due {
        state.last_write = Some(now);
        state.last_rss = rss;
        TraceStep::Write
    } else {
        TraceStep::Quiet
    }
}

/// Scrubs and clamps an optional diagnostic label/detail string so `memtrace.ndjson` never
/// persists tokens, API keys, or unbounded control text.
pub fn redact_field(input: &str) -> String {
    let redacted = goat2_secret_redaction::redact_text(input);
    let cleaned: String = redacted
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if cleaned.len() <= MAX_DETAIL_BYTES {
        return cleaned;
    }
    let mut end = MAX_DETAIL_BYTES;
    while end > 0 && !cleaned.is_char_boundary(end) {
        end -= 1;
    }
    cleaned[..end].to_owned()
}

/// Appends one RSS line. Creates the file at mode `0600` (symlink/hardlink/FIFO-safe) and rotates
/// it past 1 MiB.
pub fn write_sample(dir: &Path, rss: u64, now: SystemTime) -> io::Result<()> {
    let ms = now
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_millis();
    append_ndjson_line(dir, &format!("{{\"t\":{ms},\"rss\":{rss}}}\n"))
}

/// Appends one redacted structured diagnostic event line (e.g. watchdog/reclaim marker).
pub fn write_event(
    dir: &Path,
    rss: u64,
    label: &str,
    detail: Option<&str>,
    now: SystemTime,
) -> io::Result<()> {
    let ms = now
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_millis();
    let safe_label = redact_field(label);
    let payload = match detail {
        Some(raw) => serde_json::json!({
            "t": ms,
            "rss": rss,
            "event": safe_label,
            "detail": redact_field(raw),
        }),
        None => serde_json::json!({
            "t": ms,
            "rss": rss,
            "event": safe_label,
        }),
    };
    let mut line = serde_json::to_string(&payload).map_err(io::Error::other)?;
    line.push('\n');
    append_ndjson_line(dir, &line)
}

fn append_ndjson_line(dir: &Path, line: &str) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let path = dir.join(MEMTRACE_FILE);
    let mut file = open_private(&path)?;
    if file.metadata()?.len() >= MEMTRACE_MAX_BYTES {
        drop(file);
        rotate_private(dir, &path)?;
        file = open_private(&path)?;
    }
    file.write_all(line.as_bytes())?;
    file.sync_all()?;
    Ok(())
}

fn rotate_private(dir: &Path, path: &Path) -> io::Result<()> {
    let backup = dir.join(format!("{MEMTRACE_FILE}.1"));
    if let Ok(meta) = fs::symlink_metadata(&backup)
        && (meta.file_type().is_symlink() || meta.is_dir())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "refusing to rotate memtrace onto symlink or directory",
        ));
    }
    let _ = fs::rename(path, backup);
    Ok(())
}

fn open_private(path: &Path) -> io::Result<File> {
    if let Ok(meta) = fs::symlink_metadata(path)
        && meta.file_type().is_symlink()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "refusing to open symlinked memtrace file",
        ));
    }
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::PermissionsExt;
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(file.as_raw_fd(), &mut st) } != 0 {
            return Err(io::Error::last_os_error());
        }
        if (st.st_mode & libc::S_IFMT) != libc::S_IFREG {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "memtrace target is not a regular file",
            ));
        }
        // Reject hardlinks (nlink > 1) so writes cannot mutate another path's file.
        if st.st_nlink > 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "refusing to write hardlinked memtrace file",
            ));
        }
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

/// Handle to an active stoppable memtrace background thread.
pub struct MemtraceHandle {
    stop_signal: Arc<(Mutex<bool>, Condvar)>,
    join: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl MemtraceHandle {
    pub fn stop(&self) {
        let (lock, cvar) = &*self.stop_signal;
        if let Ok(mut stopped) = lock.lock() {
            *stopped = true;
            cvar.notify_all();
        }
        if let Ok(mut slot) = self.join.lock()
            && let Some(handle) = slot.take()
        {
            let _ = handle.join();
        }
    }
}

impl Drop for MemtraceHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Spawns one stoppable memtrace thread when `flag` is enabled; returns `None` (zero threads,
/// zero RSS reads, zero file creation) when disabled.
pub fn spawn_tracer(dir: &Path, flag: Option<&OsStr>) -> Option<MemtraceHandle> {
    if !enabled(flag) {
        return None;
    }
    let stop_signal = Arc::new((Mutex::new(false), Condvar::new()));
    let thread_signal = Arc::clone(&stop_signal);
    let dir = dir.to_path_buf();
    let handle = std::thread::Builder::new()
        .name("goat2-memtrace".to_owned())
        .spawn(move || {
            let mut state = TraceState::default();
            let mut wait = MEMTRACE_POLL_MIN;
            let (lock, cvar) = &*thread_signal;
            loop {
                let now = SystemTime::now();
                let rss = self_rss_bytes();
                if let Some(rss_bytes) = rss
                    && step(&mut state, rss_bytes, now) == TraceStep::Write
                {
                    let _ = write_sample(&dir, rss_bytes, now);
                }
                wait = next_poll_interval(rss, state.was_over, wait);
                let Ok(guard) = lock.lock() else {
                    break;
                };
                if *guard {
                    break;
                }
                let Ok((guard, _)) = cvar.wait_timeout(guard, wait) else {
                    break;
                };
                if *guard {
                    break;
                }
            }
        })
        .ok()?;
    Some(MemtraceHandle {
        stop_signal,
        join: Mutex::new(Some(handle)),
    })
}

/// Starts nothing when `flag` is off: no thread, no RSS read, no file.
/// One process-wide thread when it is on. Tests pass the flag in; they do not read the environment.
pub fn start_if_enabled(dir: &Path, flag: Option<&OsStr>) -> bool {
    if !enabled(flag) {
        return false;
    }
    static STARTED: OnceLock<Option<MemtraceHandle>> = OnceLock::new();
    STARTED.get_or_init(|| spawn_tracer(dir, flag)).is_some()
}

pub fn self_rss_bytes() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let text = fs::read_to_string("/proc/self/statm").ok()?;
        let pages: u64 = text.split_whitespace().nth(1)?.parse().ok()?;
        Some(pages.saturating_mul(page_size()))
    }
    #[cfg(target_os = "macos")]
    {
        macos_rss()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        None
    }
}

#[cfg(target_os = "macos")]
fn macos_rss() -> Option<u64> {
    let mut info = unsafe { std::mem::zeroed::<libc::proc_taskinfo>() };
    let size = libc::c_int::try_from(std::mem::size_of::<libc::proc_taskinfo>()).ok()?;
    // SAFETY: proc_pidinfo writes at most size bytes into info for this process.
    let wrote = unsafe {
        libc::proc_pidinfo(
            libc::getpid(),
            libc::PROC_PIDTASKINFO,
            0,
            (&mut info as *mut libc::proc_taskinfo).cast(),
            size,
        )
    };
    if wrote <= 0 {
        None
    } else {
        Some(info.pti_resident_size)
    }
}

#[cfg(target_os = "linux")]
fn page_size() -> u64 {
    let n = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if n > 0 { n as u64 } else { 4096 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_does_not_create_a_file() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!enabled(None));
        assert!(!enabled(Some(OsStr::new("0"))));
        assert!(!start_if_enabled(dir.path(), None));
        assert!(spawn_tracer(dir.path(), None).is_none());
        assert!(!dir.path().join(MEMTRACE_FILE).exists());
    }

    #[test]
    fn crossing_the_threshold_writes_mode_0600() {
        let dir = tempfile::tempdir().unwrap();
        let now = UNIX_EPOCH + Duration::from_secs(10);
        let mut state = TraceState::default();
        assert_eq!(
            step(&mut state, MEMTRACE_RSS_THRESHOLD_BYTES - 1, now),
            TraceStep::Quiet
        );
        assert_eq!(
            step(&mut state, MEMTRACE_RSS_THRESHOLD_BYTES, now),
            TraceStep::Write
        );
        write_sample(dir.path(), MEMTRACE_RSS_THRESHOLD_BYTES, now).unwrap();
        let path = dir.path().join(MEMTRACE_FILE);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert!(fs::read_to_string(&path).unwrap().contains("rss"));
    }

    #[test]
    fn write_event_redacts_secrets_and_clamps_control_chars() {
        let dir = tempfile::tempdir().unwrap();
        let now = UNIX_EPOCH + Duration::from_secs(20);
        write_event(
            dir.path(),
            MEMTRACE_RSS_THRESHOLD_BYTES,
            "watchdog\nreclaim",
            Some("Authorization: Bearer sk-1234567890abcdefghijklmnop"),
            now,
        )
        .unwrap();
        let content = fs::read_to_string(dir.path().join(MEMTRACE_FILE)).unwrap();
        assert!(!content.contains("sk-1234567890"));
        assert!(content.contains("watchdog reclaim"));
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlink_and_hardlink_targets() {
        let dir = tempfile::tempdir().unwrap();
        let victim = dir.path().join("victim.txt");
        fs::write(&victim, b"keep-me").unwrap();
        std::os::unix::fs::symlink(&victim, dir.path().join(MEMTRACE_FILE)).unwrap();
        let now = UNIX_EPOCH + Duration::from_secs(30);
        assert!(write_sample(dir.path(), 1234, now).is_err());
        assert_eq!(fs::read_to_string(&victim).unwrap(), "keep-me");

        fs::remove_file(dir.path().join(MEMTRACE_FILE)).unwrap();
        fs::hard_link(&victim, dir.path().join(MEMTRACE_FILE)).unwrap();
        assert!(write_sample(dir.path(), 1234, now).is_err());
        assert_eq!(fs::read_to_string(&victim).unwrap(), "keep-me");
    }

    #[test]
    fn adaptive_poll_interval_backs_off_when_low_and_snaps_back_near_threshold() {
        let low = Some(128 * 1024 * 1024);
        let p1 = next_poll_interval(low, false, MEMTRACE_POLL_MIN);
        assert_eq!(p1, Duration::from_secs(15));
        let p2 = next_poll_interval(low, false, p1);
        assert_eq!(p2, Duration::from_secs(30));
        let p3 = next_poll_interval(low, false, p2);
        assert_eq!(p3, MEMTRACE_POLL_MAX);
        // Near threshold (>= 75% of 1 GiB) snaps immediately back to 5s.
        let near = Some(800 * 1024 * 1024);
        assert_eq!(next_poll_interval(near, false, p3), MEMTRACE_POLL_MIN);
        assert_eq!(next_poll_interval(low, true, p3), MEMTRACE_POLL_MIN);
    }

    #[test]
    fn spawn_tracer_stops_cleanly_on_request() {
        let dir = tempfile::tempdir().unwrap();
        let handle = spawn_tracer(dir.path(), Some(OsStr::new("1"))).unwrap();
        let started = std::time::Instant::now();
        handle.stop();
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
