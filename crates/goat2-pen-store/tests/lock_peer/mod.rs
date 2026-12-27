//! Another process on a home's lock files, with the system calls Go makes (`pen/internal/state/lock_unix.go` and
//! `lock_windows.go`) and not the store's own: `flock` on Unix, `LockFileEx` on byte 0 only on Windows. It is this test
//! executable started again on the test that calls [`serve`].

use std::fs::{File, OpenOptions};
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

const MODE: &str = "PEN_LOCK_PEER";

/// Go's `lockFile`: false when another holds the lock.
#[cfg(unix)]
fn lock_file(f: &File, wait: bool) -> bool {
    use std::os::fd::AsRawFd as _;
    let how = libc::LOCK_EX | if wait { 0 } else { libc::LOCK_NB };
    loop {
        // SAFETY: f is open for the whole call.
        if unsafe { libc::flock(f.as_raw_fd(), how) } == 0 {
            return true;
        }
        let e = std::io::Error::last_os_error();
        match e.raw_os_error() {
            Some(libc::EINTR) => {}
            Some(libc::EWOULDBLOCK) => return false,
            _ => panic!("flock: {e}"),
        }
    }
}

/// Go's `lockFile`: false when another holds the lock.
#[cfg(windows)]
fn lock_file(f: &File, wait: bool) -> bool {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Foundation::ERROR_LOCK_VIOLATION;
    use windows_sys::Win32::Storage::FileSystem::{
        LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY, LockFileEx,
    };
    use windows_sys::Win32::System::IO::OVERLAPPED;
    let flags = LOCKFILE_EXCLUSIVE_LOCK | if wait { 0 } else { LOCKFILE_FAIL_IMMEDIATELY };
    let mut overlapped = OVERLAPPED::default();
    // SAFETY: f is open and overlapped lives for the whole call, which is synchronous on this handle.
    if unsafe { LockFileEx(f.as_raw_handle(), flags, 0, 1, 0, &mut overlapped) } != 0 {
        return true;
    }
    let e = std::io::Error::last_os_error();
    assert_eq!(
        e.raw_os_error(),
        Some(ERROR_LOCK_VIOLATION as i32),
        "LockFileEx: {e}"
    );
    false
}

/// The child's side: does what the parent asked and returns true, or returns false in the test itself.
pub fn serve() -> bool {
    let Ok(mode) = std::env::var(MODE) else {
        return false;
    };
    let (verb, path) = mode.split_once(' ').expect("a verb and a path");
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .expect("open the lock file");
    let say = |what: &str| {
        let mut out = std::io::stdout().lock();
        writeln!(out, "\npeer: {what}")
            .and_then(|()| out.flush())
            .expect("answer");
    };
    match verb {
        "hold" => {
            assert!(lock_file(&f, true));
            say("locked");
            let _ = std::io::stdin().read_to_end(&mut Vec::new());
        }
        "try" => say(if lock_file(&f, false) { "got" } else { "busy" }),
        _ => panic!("unknown verb {verb}"),
    }
    true
}

/// The peer, and its first answer (empty when it gave none within a minute).
fn start(test: &str, verb: &str, path: &Path) -> (Child, String) {
    let mut child = Command::new(std::env::current_exe().expect("this test"))
        .args(["--exact", test, "--nocapture", "--test-threads=1"])
        .env(MODE, format!("{verb} {}", path.display()))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn the lock peer");
    let mut lines = BufReader::new(child.stdout.take().expect("stdout")).lines();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        // Reads to the end, so the peer's last output never meets a closed pipe.
        while let Some(Ok(line)) = lines.next() {
            if let Some(answer) = line.strip_prefix("peer: ") {
                let _ = tx.send(answer.to_owned());
            }
        }
    });
    let answer = rx.recv_timeout(Duration::from_secs(60)).unwrap_or_default();
    (child, answer)
}

/// Asks once whether another process gets the lock: "got" or "busy".
pub fn try_lock(test: &str, path: &Path) -> String {
    let (mut child, answer) = start(test, "try", path);
    if answer.is_empty() {
        let _ = child.kill();
    }
    assert!(child.wait().expect("wait for the lock peer").success());
    answer
}

/// Another process holding a lock until it is released.
pub struct Holder(Child);

impl Holder {
    pub fn hold(test: &str, path: &Path) -> Holder {
        // The holder proves it holds the lock before the test goes on.
        let (child, answer) = start(test, "hold", path);
        let holder = Holder(child);
        assert_eq!(answer, "locked", "the holder did not report the lock");
        holder
    }

    pub fn release(mut self) {
        drop(self.0.stdin.take());
        assert!(self.0.wait().expect("wait for the holder").success());
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
