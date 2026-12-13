//! Opt-in RSS trace. Off unless GOAT2_MEMTRACE is 1, true, or on.
//! When it is off, nothing reads RSS and nothing creates a file.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const MEMTRACE_ENV: &str = "GOAT2_MEMTRACE";
pub const MEMTRACE_RSS_THRESHOLD_BYTES: u64 = 1024 * 1024 * 1024;
pub const MEMTRACE_FILE: &str = "memtrace.ndjson";
const MEMTRACE_MAX_BYTES: u64 = 1024 * 1024;
const SAMPLE_GAP: Duration = Duration::from_secs(60);
const GROWTH_BYTES: u64 = 64 * 1024 * 1024;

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

pub fn enabled(value: Option<&std::ffi::OsStr>) -> bool {
    let Some(value) = value else {
        return false;
    };
    let Some(text) = value.to_str() else {
        return false;
    };
    matches!(text, "1" | "true" | "on")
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

/// Appends one line. Creates the file at mode 0600 and rotates it past 1 MiB.
pub fn write_sample(dir: &Path, rss: u64, now: SystemTime) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let path = dir.join(MEMTRACE_FILE);
    if fs::symlink_metadata(&path).is_ok_and(|meta| meta.len() >= MEMTRACE_MAX_BYTES) {
        let _ = fs::rename(&path, dir.join(format!("{MEMTRACE_FILE}.1")));
    }
    let mut file = open_private(&path)?;
    let ms = now
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_millis();
    writeln!(file, "{{\"t\":{ms},\"rss\":{rss}}}")?;
    file.sync_all()?;
    Ok(())
}

fn open_private(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

/// Starts nothing when `flag` is off: no thread, no RSS read, no file.
/// One process-wide thread when it is on. Tests pass the flag in; they do not read the environment.
pub fn start_if_enabled(dir: &Path, flag: Option<&std::ffi::OsStr>) -> bool {
    if !enabled(flag) {
        return false;
    }
    static STARTED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    let dir = dir.to_path_buf();
    STARTED.get_or_init(|| {
        let _ = std::thread::Builder::new()
            .name("goat2-memtrace".to_owned())
            .spawn(move || {
                let mut state = TraceState::default();
                loop {
                    let now = SystemTime::now();
                    if let Some(rss) = self_rss_bytes()
                        && step(&mut state, rss, now) == TraceStep::Write
                    {
                        let _ = write_sample(&dir, rss, now);
                    }
                    std::thread::sleep(Duration::from_secs(5));
                }
            });
    });
    true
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
        assert!(!enabled(Some(std::ffi::OsStr::new("0"))));
        assert!(!start_if_enabled(dir.path(), None));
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
}
