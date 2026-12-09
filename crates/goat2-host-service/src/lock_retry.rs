//! Bounded retry of a file operation that antivirus scanning briefly blocks on Windows (#4763).
//!
//! Windows Defender and other real-time scanners open a file that was just written or run (a staged
//! goat2-host.exe after its version probe, a launcher shim) without sharing it for a moment: a rename,
//! a delete or a start of that file then fails with ERROR_ACCESS_DENIED (5), ERROR_SHARING_VIOLATION
//! (32) or ERROR_LOCK_VIOLATION (33) and succeeds a second later. Those three codes are retried on a
//! short backoff on Windows only; on Unix the same numbers mean other errors (EIO, EPIPE, EDOM) and
//! nothing is retried. Every other error is returned at once.

use std::time::Duration;

/// The waits between attempts: 50 ms doubling to 1 s, about 11.5 s in all.
pub const BACKOFF: [Duration; 15] = {
    let ms = [
        50, 100, 200, 400, 800, 1000, 1000, 1000, 1000, 1000, 1000, 1000, 1000, 1000, 1000,
    ];
    let mut out = [Duration::ZERO; 15];
    let mut i = 0;
    while i < ms.len() {
        out[i] = Duration::from_millis(ms[i]);
        i += 1;
    }
    out
};

/// Whether `code` is a Windows error a scanner's brief lock produces. Pure, tested on every OS.
#[must_use]
pub fn is_transient_lock_code(code: i32, windows: bool) -> bool {
    windows && matches!(code, 5 | 32 | 33)
}

/// Whether `err` is a brief lock on this OS (never on Unix).
#[must_use]
pub fn is_transient_lock(err: &std::io::Error) -> bool {
    err.raw_os_error()
        .is_some_and(|code| is_transient_lock_code(code, cfg!(windows)))
}

/// Whether an error text ends in a brief-lock `(os error N)` on this OS: for errors already turned
/// into text (a failed program start reported by a runner).
#[must_use]
pub fn is_transient_lock_text(text: &str, windows: bool) -> bool {
    [5, 32, 33].into_iter().any(|code| {
        is_transient_lock_code(code, windows) && text.contains(&format!("(os error {code})"))
    })
}

/// Runs `op` until it succeeds, fails with an error `transient` does not accept, or [BACKOFF] runs
/// out; `sleep` waits between attempts (tests pass a recorder, so no real time passes).
pub fn retry_with<T, E>(
    mut op: impl FnMut() -> Result<T, E>,
    transient: impl Fn(&E) -> bool,
    mut sleep: impl FnMut(Duration),
) -> Result<T, E> {
    let mut waits = BACKOFF.iter();
    loop {
        match op() {
            Err(err) if transient(&err) => match waits.next() {
                Some(wait) => sleep(*wait),
                None => return Err(err),
            },
            other => return other,
        }
    }
}

/// [retry_with] for an I/O operation on this OS, sleeping the thread.
pub fn retry_io<T>(op: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    retry_with(op, is_transient_lock, std::thread::sleep)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    #[test]
    fn only_windows_lock_codes_are_transient() {
        for code in [5, 32, 33] {
            assert!(is_transient_lock_code(code, true), "{code}");
            assert!(!is_transient_lock_code(code, false), "{code} on Unix");
        }
        for code in [2, 3, 26, 80, 183] {
            assert!(!is_transient_lock_code(code, true), "{code}");
        }
        assert!(is_transient_lock_text(
            "could not start: The process cannot access the file because it is being used by another process. (os error 32)",
            true
        ));
        assert!(!is_transient_lock_text(
            "Input/output error (os error 5)",
            false
        ));
        assert!(!is_transient_lock_text("(os error 2)", true));
    }

    #[test]
    fn a_lock_that_clears_is_retried_on_the_backoff() {
        let mut attempts = 0;
        let mut waits = Vec::new();
        let result = retry_with(
            || {
                attempts += 1;
                if attempts <= 3 {
                    Err(io::Error::from_raw_os_error(32))
                } else {
                    Ok(attempts)
                }
            },
            |e: &io::Error| e.raw_os_error() == Some(32),
            |d| waits.push(d),
        );
        assert_eq!(result.unwrap(), 4);
        assert_eq!(waits, [50, 100, 200].map(Duration::from_millis).to_vec());
    }

    #[test]
    fn another_error_is_returned_at_once_and_a_lasting_lock_gives_up() {
        let mut attempts = 0;
        let mut waits = Vec::new();
        let err = retry_with(
            || -> io::Result<()> {
                attempts += 1;
                Err(io::Error::from_raw_os_error(2))
            },
            |e: &io::Error| e.raw_os_error() == Some(32),
            |d| waits.push(d),
        )
        .unwrap_err();
        assert_eq!((err.raw_os_error(), attempts, waits.len()), (Some(2), 1, 0));

        let mut attempts = 0;
        let mut total = Duration::ZERO;
        let err = retry_with(
            || -> io::Result<()> {
                attempts += 1;
                Err(io::Error::from_raw_os_error(32))
            },
            |e: &io::Error| e.raw_os_error() == Some(32),
            |d| total += d,
        )
        .unwrap_err();
        assert_eq!(err.raw_os_error(), Some(32));
        assert_eq!(attempts, BACKOFF.len() + 1);
        assert_eq!(total, Duration::from_millis(11_550));
    }
}
