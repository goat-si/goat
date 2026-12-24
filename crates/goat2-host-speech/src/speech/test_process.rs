//! Whether a process a test started has ended, asked while the system may be reaping it.

use std::time::{Duration, Instant};

/// `pid` no longer runs: it does not exist, or it ended and waits to be reaped.
fn process_is_gone(pid: i32) -> bool {
    // SAFETY: signal 0 probes process existence without delivering a signal.
    if unsafe { libc::kill(pid, 0) != 0 } {
        return true;
    }
    cfg!(target_os = "linux")
        && stat_says_ended(std::fs::read_to_string(format!("/proc/{pid}/stat")))
}

/// What `/proc/<pid>/stat` says about a process that existed a moment ago. It can be reaped between
/// the signal probe and this read, or during it: then the file is missing (ENOENT) or the read
/// fails with ESRCH, and the process has ended. Taking that for "still alive" made a clean shutdown
/// look like a surviving orphan.
fn stat_says_ended(stat: std::io::Result<String>) -> bool {
    match stat {
        // The state follows the command name, which can itself hold parentheses.
        Ok(stat) => stat
            .rsplit(')')
            .next()
            .is_some_and(|rest| rest.trim_start().starts_with(['Z', 'X'])),
        Err(err) => {
            err.kind() == std::io::ErrorKind::NotFound || err.raw_os_error() == Some(libc::ESRCH)
        }
    }
}

/// Waits until every process in `pids` has ended. One seen ended is never asked about again (its id
/// may be reused). Panics naming those left after ten seconds.
pub(super) async fn wait_ended(pids: &[i32], after: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut left = pids.to_vec();
    loop {
        left.retain(|pid| !process_is_gone(*pid));
        if left.is_empty() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{left:?} of {pids:?} outlived {after}"
        );
        // discipline-allow: test-fixed-sleep poll interval of a bounded wait for OS process exit
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[test]
fn a_process_reaped_between_the_probe_and_the_stat_read_has_ended() {
    let missing = std::io::Error::from(std::io::ErrorKind::NotFound);
    assert!(stat_says_ended(Err(missing)), "reaped before the open");
    let gone = std::io::Error::from_raw_os_error(libc::ESRCH);
    assert!(stat_says_ended(Err(gone)), "reaped before the read");
    assert!(stat_says_ended(Ok("12 (sleep) Z 1 12".into())));
    assert!(stat_says_ended(Ok("12 (a) S) X 1 12".into())));
    assert!(!stat_says_ended(Ok("12 (sleep) S 1 12".into())));
    assert!(!stat_says_ended(Ok("12 (Z) R 1 12".into())));
    // Anything else proves nothing.
    let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
    assert!(!stat_says_ended(Err(denied)));
}
