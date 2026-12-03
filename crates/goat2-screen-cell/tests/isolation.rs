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
    let probe_file =
        std::env::temp_dir().join(format!("goat2-seatbelt-probe-{}.txt", std::process::id()));
    std::fs::write(&probe_file, "secret-probe-data").unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "macos_isolation_probe_child", "--nocapture"])
        .env("GOAT2_TEST_ISOLATION_PROBE", "yes")
        .env("GOAT2_TEST_PROBE_FILE", &probe_file)
        .output()
        .unwrap();
    let _ = std::fs::remove_file(&probe_file);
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
    // Capture probe paths before `isolation::apply()` clears the process environment.
    let probe_file = std::env::var_os("GOAT2_TEST_PROBE_FILE").expect("probe file env");
    let home_ssh = std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".ssh"));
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
    assert_eq!(
        std::fs::File::open(&probe_file).unwrap_err().raw_os_error(),
        Some(libc::EPERM)
    );
    if let Some(ssh_dir) = home_ssh {
        let err = std::fs::metadata(&ssh_dir).unwrap_err();
        assert_eq!(
            err.raw_os_error(),
            Some(libc::EPERM),
            "expected EPERM reading ~/.ssh metadata, got {err:?}"
        );
    }
    // Verify `kern.proc.all` sysctl is blocked by the allowlisted sysctl-read policy.
    let mut len: libc::size_t = 0;
    let rc = unsafe {
        libc::sysctlbyname(
            c"kern.proc.all".as_ptr(),
            std::ptr::null_mut(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    assert_eq!(rc, -1);
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::EPERM)
    );
    // On macOS Seatbelt, `(deny network*)` blocks `network-outbound`/`network-bind` (e.g.
    // `connect`/`bind`) with EPERM even when an fd slot is free after closing stdin.
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0) };
    if fd >= 0 {
        let addr = libc::sockaddr_in {
            sin_len: std::mem::size_of::<libc::sockaddr_in>() as u8,
            sin_family: libc::AF_INET as libc::sa_family_t,
            sin_port: 80u16.to_be(),
            sin_addr: libc::in_addr {
                s_addr: u32::from_be_bytes([127, 0, 0, 1]).to_be(),
            },
            sin_zero: [0; 8],
        };
        let rc = unsafe {
            libc::connect(
                fd,
                (&addr as *const libc::sockaddr_in).cast(),
                std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
            )
        };
        let connect_err = std::io::Error::last_os_error().raw_os_error();
        unsafe { libc::close(fd) };
        assert_eq!(rc, -1, "Seatbelt must deny outbound connect");
        assert_eq!(connect_err, Some(libc::EPERM));
    } else {
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::EPERM)
        );
    }
    let argv = [c"/usr/bin/true".as_ptr(), std::ptr::null()];
    let envp = [std::ptr::null()];
    let rc = unsafe { libc::execve(c"/usr/bin/true".as_ptr(), argv.as_ptr(), envp.as_ptr()) };
    assert_eq!(rc, -1, "Seatbelt must deny exec");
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
