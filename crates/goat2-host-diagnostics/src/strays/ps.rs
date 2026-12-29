//! The process table: one bounded `ps` run, its rows, and the signals a cleanup sends.

#[cfg(unix)]
use std::time::{Duration, Instant};

use chrono::{NaiveDate, NaiveTime};

use super::ProcessRow;

#[cfg(unix)]
const MAX_PS_OUTPUT_BYTES: usize = 8 * 1024 * 1024;

#[cfg(unix)]
const PS_TIMEOUT: Duration = Duration::from_secs(5);

/// Parse lines from `LC_ALL=C TZ=UTC ps -axww -o pid=,ppid=,uid=,lstart=,command=`.
pub fn parse_ps_rows(stdout: &str) -> Vec<ProcessRow> {
    let mut rows = Vec::new();
    for line in stdout.lines() {
        if let Some(row) = parse_ps_line(line) {
            rows.push(row);
        }
    }
    rows
}

fn parse_ps_line(line: &str) -> Option<ProcessRow> {
    let mut rest = line.trim_start();
    if rest.is_empty() {
        return None;
    }

    let (pid_tok, after) = split_ws_token(rest)?;
    let pid: u32 = pid_tok.parse().ok()?;
    rest = after.trim_start();

    let (ppid_tok, after) = split_ws_token(rest)?;
    let ppid: u32 = ppid_tok.parse().ok()?;
    rest = after.trim_start();

    let (uid_tok, after) = split_ws_token(rest)?;
    let uid: u32 = uid_tok.parse().ok()?;
    rest = after.trim_start();

    let (started_at_ms, command) = parse_lstart_then_rest(rest)?;

    Some(ProcessRow {
        pid,
        ppid,
        uid,
        started_at_ms,
        command: command.to_owned(),
    })
}

/// Parses `lstart` at the start of `rest` and returns its epoch milliseconds with the text after
/// it. In `LC_ALL=C` it has 5 whitespace-separated fields, `Weekday Month Day HH:MM:SS Year`
/// (`Sun Oct 19 08:20:11 2026` or `Tue Oct  7 09:01:02 2026`), read in `TZ=UTC`. The rest (the
/// command) must follow at least one space after the year.
pub(crate) fn parse_lstart_then_rest(rest: &str) -> Option<(i64, &str)> {
    let (wday_tok, after) = split_ws_token(rest)?;
    if !is_ascii_weekday(wday_tok) {
        return None;
    }
    let rest = after.trim_start();

    let (mon_tok, after) = split_ws_token(rest)?;
    let month = parse_month(mon_tok)?;
    let rest = after.trim_start();

    let (day_tok, after) = split_ws_token(rest)?;
    let day: u32 = day_tok.parse().ok()?;
    let rest = after.trim_start();

    let (time_tok, after) = split_ws_token(rest)?;
    let time = NaiveTime::parse_from_str(time_tok, "%H:%M:%S").ok()?;
    let rest = after.trim_start();

    let (year_tok, after) = split_ws_token(rest)?;
    if year_tok.len() != 4 {
        return None;
    }
    let year: i32 = year_tok.parse().ok()?;

    let command = after.trim_start();
    if after.len() == command.len() {
        return None;
    }

    let date = NaiveDate::from_ymd_opt(year, month, day)?;
    Some((date.and_time(time).and_utc().timestamp_millis(), command))
}

pub(crate) fn split_ws_token(input: &str) -> Option<(&str, &str)> {
    let end = input
        .find(|c: char| c.is_ascii_whitespace())
        .unwrap_or(input.len());
    if end == 0 {
        return None;
    }
    Some((&input[..end], &input[end..]))
}

fn is_ascii_weekday(tok: &str) -> bool {
    matches!(tok, "Mon" | "Tue" | "Wed" | "Thu" | "Fri" | "Sat" | "Sun")
}

fn parse_month(tok: &str) -> Option<u32> {
    match tok {
        "Jan" => Some(1),
        "Feb" => Some(2),
        "Mar" => Some(3),
        "Apr" => Some(4),
        "May" => Some(5),
        "Jun" => Some(6),
        "Jul" => Some(7),
        "Aug" => Some(8),
        "Sep" => Some(9),
        "Oct" => Some(10),
        "Nov" => Some(11),
        "Dec" => Some(12),
        _ => None,
    }
}

/// Abstraction over OS process listing and signaling for unit testing.
pub trait ProcessInspector: Send + Sync {
    fn supported(&self) -> bool;
    fn self_uid(&self) -> Option<u32>;
    fn list_processes(&self) -> Result<Vec<ProcessRow>, String>;
    fn send_term(&self, pid: u32) -> Result<(), String>;
    fn send_kill(&self, pid: u32) -> Result<(), String>;
    fn is_alive(&self, pid: u32) -> bool;
}

/// Default OS-backed process inspector (Unix `ps` + `libc::kill`; unsupported on Windows).
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemProcessInspector;

/// Output of one bounded `ps` run. The text holds raw process command lines when the format asks
/// for them: parse it in memory and never log, serialize or return it.
#[cfg(unix)]
pub(crate) struct PsOutput {
    pub(crate) stdout: String,
    /// True when the output hit [MAX_PS_OUTPUT_BYTES] and its end was dropped.
    pub(crate) truncated: bool,
}

/// Runs `LC_ALL=C TZ=UTC ps -axww -o <format>` with a [PS_TIMEOUT] deadline, keeping at most
/// [MAX_PS_OUTPUT_BYTES] of its output. Errors are fixed text plus an I/O error or exit status, never
/// any of the output.
#[cfg(unix)]
pub(crate) fn run_ps(format: &str) -> Result<PsOutput, String> {
    use std::io::Read;
    use std::process::Stdio;

    let mut ps = goat2_host_kit::fenced_start::system_command("ps").map_err(|e| {
        goat2_host_kit::fenced_start::log_refusal("ps", &e);
        format!("failed to spawn ps: {e}")
    })?;
    // Spawned under the host's spawn lock (goat2_engine_api::spawn_guard): the stdout pipe is made
    // there, so no guarded spawn on another thread inherits it (an unguarded one still can until
    // every site uses the lock). Only the spawn holds the lock.
    let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| {
        ps.args(["-axww", "-o", format])
            .env("LC_ALL", "C")
            .env("TZ", "UTC")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
    })
    .map_err(|e| format!("failed to spawn ps: {e}"))?;

    let mut stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| "ps stdout pipe unavailable".to_owned())?;

    let reader_handle = std::thread::spawn(move || -> Result<(Vec<u8>, bool), String> {
        let mut buf = Vec::new();
        let mut truncated = false;
        let mut chunk = [0u8; 8192];
        loop {
            match stdout_pipe.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    let remaining = MAX_PS_OUTPUT_BYTES.saturating_sub(buf.len());
                    if n > remaining {
                        truncated = true;
                    }
                    if remaining > 0 {
                        buf.extend_from_slice(&chunk[..n.min(remaining)]);
                    }
                }
                Err(e) => return Err(format!("failed reading ps output: {e}")),
            }
        }
        Ok((buf, truncated))
    });

    let deadline = Instant::now() + PS_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = reader_handle.join();
                    return Err("ps timed out".to_owned());
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader_handle.join();
                return Err(format!("failed waiting for ps: {e}"));
            }
        }
    };

    let (raw_bytes, truncated) = reader_handle
        .join()
        .map_err(|_| "ps output reader panicked".to_owned())??;

    if !status.success() {
        return Err(format!("ps exited with status {status}"));
    }

    Ok(PsOutput {
        stdout: String::from_utf8_lossy(&raw_bytes).into_owned(),
        truncated,
    })
}

/// Parse a bounded `ps` run into [`ProcessRow`] entries, failing closed when the output hit
/// [`MAX_PS_OUTPUT_BYTES`].
///
/// A truncated process table may omit a live launcher/parent PID, which would cause
/// [`super::classify::classify_candidate_in_table`] to treat a live child as detached and risk signaling it.
#[cfg(unix)]
pub(crate) fn parse_ps_output(output: &PsOutput) -> Result<Vec<ProcessRow>, String> {
    if output.truncated {
        return Err("ps output exceeded 8 MiB limit; refusing partial stray scan".to_owned());
    }
    Ok(parse_ps_rows(&output.stdout))
}

impl ProcessInspector for SystemProcessInspector {
    fn supported(&self) -> bool {
        cfg!(unix)
    }

    fn self_uid(&self) -> Option<u32> {
        #[cfg(unix)]
        {
            // SAFETY: geteuid has no preconditions and always succeeds.
            Some(unsafe { libc::geteuid() })
        }
        #[cfg(not(unix))]
        {
            None
        }
    }

    fn list_processes(&self) -> Result<Vec<ProcessRow>, String> {
        #[cfg(unix)]
        {
            let output = run_ps("pid=,ppid=,uid=,lstart=,command=")?;
            parse_ps_output(&output)
        }
        #[cfg(not(unix))]
        {
            Ok(Vec::new())
        }
    }

    fn send_term(&self, pid: u32) -> Result<(), String> {
        #[cfg(unix)]
        {
            send_unix_signal(pid, libc::SIGTERM, "SIGTERM")
        }
        #[cfg(not(unix))]
        {
            let _ = pid;
            Err("stray process signaling is unsupported on this platform".to_owned())
        }
    }

    fn send_kill(&self, pid: u32) -> Result<(), String> {
        #[cfg(unix)]
        {
            send_unix_signal(pid, libc::SIGKILL, "SIGKILL")
        }
        #[cfg(not(unix))]
        {
            let _ = pid;
            Err("stray process signaling is unsupported on this platform".to_owned())
        }
    }

    fn is_alive(&self, pid: u32) -> bool {
        #[cfg(unix)]
        {
            if pid == 0 || pid > i32::MAX as u32 {
                return false;
            }
            // SAFETY: signal 0 only checks existence/permissions for positive pid.
            let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
            if rc == 0 {
                return true;
            }
            std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
        }
        #[cfg(not(unix))]
        {
            let _ = pid;
            false
        }
    }
}

#[cfg(unix)]
fn send_unix_signal(pid: u32, sig: libc::c_int, sig_name: &str) -> Result<(), String> {
    if pid == 0 || pid > i32::MAX as u32 {
        return Err(format!("refusing to send {sig_name} to invalid pid {pid}"));
    }
    // SAFETY: pid is strictly positive and fits in libc::pid_t.
    let rc = unsafe { libc::kill(pid as libc::pid_t, sig) };
    if rc == 0 {
        return Ok(());
    }
    let err = std::io::Error::last_os_error();
    Err(format!("could not send {sig_name} to pid {pid}: {err}"))
}
