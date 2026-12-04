#![cfg(any(target_os = "linux", target_os = "macos"))]

#[path = "../src/isolation.rs"]
mod isolation;

use std::process::Command;

#[cfg(target_os = "linux")]
#[test]
fn isolation_restricts_system_calls() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "isolation_probe_child", "--nocapture"])
        .env("GOAT2_TEST_ISOLATION_PROBE", "yes")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "probe failed: {} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(target_os = "linux")]
#[test]
fn isolation_probe_child() {
    if std::env::var_os("GOAT2_TEST_ISOLATION_PROBE").is_none() {
        return;
    }
    isolation::apply().unwrap();
    assert!(std::env::vars_os().next().is_none());
    assert_eq!(
        std::fs::File::open("/etc/passwd")
            .unwrap_err()
            .raw_os_error(),
        Some(libc::EPERM)
    );
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0) };
    assert_eq!(fd, -1);
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::EPERM)
    );
    let pid = unsafe { libc::fork() };
    if pid == 0 {
        unsafe { libc::_exit(1) }
    }
    assert_eq!(pid, -1);
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::EPERM)
    );
    let args = [std::ptr::null::<libc::c_char>()];
    let rc = unsafe { libc::execve(c"/bin/true".as_ptr(), args.as_ptr(), args.as_ptr()) };
    assert_eq!(rc, -1);
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::EPERM)
    );
}

#[cfg(target_os = "macos")]
#[test]
fn macos_isolation_restricts_reads_network_and_fork() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "macos_isolation_probe_child", "--nocapture"])
        .env("GOAT2_TEST_ISOLATION_PROBE", "yes")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "probe failed: {} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(target_os = "macos")]
#[test]
fn macos_isolation_probe_child() {
    if std::env::var_os("GOAT2_TEST_ISOLATION_PROBE").is_none() {
        return;
    }
    isolation::apply().unwrap();
    assert!(std::env::vars_os().next().is_none());
    // Free fd 0 so open() reaches Seatbelt's read-deny check rather than hitting RLIMIT_NOFILE.
    unsafe { libc::close(0) };
    assert_eq!(
        std::fs::File::open("/etc/passwd")
            .unwrap_err()
            .raw_os_error(),
        Some(libc::EPERM)
    );
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0) };
    assert_eq!(fd, -1);
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::EPERM)
    );
    let pid = unsafe { libc::fork() };
    if pid == 0 {
        unsafe { libc::_exit(1) }
    }
    assert_eq!(pid, -1);
}
