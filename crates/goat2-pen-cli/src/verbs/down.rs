//! `down`: stop this node. With no daemon answering, the `down` marker keeps a supervisor (GOAT's host) from
//! starting it again (`pen is not running`). Otherwise the implementation is checked on the connection that then
//! carries `stop` (a Go daemon is refused, exit 1, and gets nothing but the check line), the daemon writes `down`
//! and answers, and `down` waits up to 10 s for its process to end. goat2-pen-rust installs no service (D6), so it
//! never stops one; `goat2-pen-rust yield` is the rollback that writes no marker.
//!
//! Owner: lane P2-A (runtime + control). Ports: `pen/internal/cli/down.go`, `proc_unix.go` / `proc_windows.go`
//! (`waitExit`).

use std::time::Duration;

use goat2_pen_store::dirs::DOWN_MARKER;

use super::Invocation;
use super::common::{CHECK_DEADLINE, Dialed, Flags, answer_error, dial_checked, fail, open_state};

/// `downWait`.
const DOWN_WAIT: Duration = Duration::from_secs(10);

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    if Flags::new("down").parse(inv.args).is_err() {
        return 2;
    }
    let home = match open_state(inv.channel) {
        Ok(h) => h,
        Err(e) => return fail(e),
    };
    let mut conn = match dial_checked(&home) {
        Ok(Dialed::NotRunning) => {
            if let Err(e) = home.write_atomic(DOWN_MARKER, b"", 0o600) {
                return fail(e);
            }
            println!("pen is not running");
            return 0;
        }
        Ok(Dialed::Rust(c)) => c,
        Err(e) => return fail(e),
    };
    let pid = conn.pid();
    if let Err(e) = conn.send(b"{\"op\":\"stop\"}") {
        return fail(e);
    }
    match conn.next(Some(CHECK_DEADLINE)) {
        Ok(line) => {
            if let Some(e) = answer_error(&line) {
                return fail(e);
            }
        }
        Err(e) => return fail(e),
    }
    if !wait_exit(pid, DOWN_WAIT) {
        println!("pen is still stopping (pid {pid})");
        return 0;
    }
    println!("stopped pen");
    0
}

/// `waitExit`: whether process `pid` ended within `d`.
fn wait_exit(pid: i64, d: Duration) -> bool {
    if pid <= 0 {
        return true;
    }
    #[cfg(unix)]
    {
        let Ok(pid) = libc::pid_t::try_from(pid) else {
            return true;
        };
        let deadline = std::time::Instant::now() + d;
        // SAFETY: signal 0 only checks that the process exists.
        while unsafe { libc::kill(pid, 0) } == 0 {
            if std::time::Instant::now() > deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        true
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{
            CloseHandle, ERROR_INVALID_PARAMETER, GetLastError, WAIT_OBJECT_0,
        };
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
        };
        let Ok(pid) = u32::try_from(pid) else {
            return true;
        };
        // SAFETY: plain Win32 calls on a handle this function owns and closes.
        unsafe {
            let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if h.is_null() {
                return GetLastError() == ERROR_INVALID_PARAMETER;
            }
            let ms = u32::try_from(d.as_millis()).unwrap_or(u32::MAX);
            let ev = WaitForSingleObject(h, ms);
            CloseHandle(h);
            ev == WAIT_OBJECT_0
        }
    }
}
