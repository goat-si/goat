//! Whether this host lets an unprivileged process make a user namespace. Without one (Ubuntu's AppArmor
//! default) the launcher cannot protect a writable workspace and must refuse to run anything in it.

use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Command, Output};
use std::sync::LazyLock;

/// The stage the launcher names when it cannot protect a workspace.
pub const STAGE: &str = "linux_workspace_protect";

pub fn os(rc: libc::c_int) -> io::Result<()> {
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Enter a user namespace where this process is `uid`. Only makes async-signal-safe calls.
pub fn enter_user_namespace(map: &str) -> io::Result<()> {
    // SAFETY: plain syscalls on constant strings and a borrowed buffer.
    unsafe {
        os(libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNS))?;
        for (file, text) in [
            (c"/proc/self/setgroups", "deny"),
            (c"/proc/self/uid_map", map),
            (c"/proc/self/gid_map", map),
        ] {
            let fd = libc::open(file.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC);
            if fd < 0 || libc::write(fd, text.as_ptr().cast(), text.len()) < 0 {
                return Err(io::Error::last_os_error());
            }
            libc::close(fd);
        }
        os(libc::mount(
            c"none".as_ptr(),
            c"/".as_ptr(),
            std::ptr::null(),
            libc::MS_REC | libc::MS_PRIVATE,
            std::ptr::null(),
        ))
    }
}

/// With GOAT2_REQUIRE_USERNS=1 a system that blocks them fails the test, so that a passing run proves the fence.
pub fn namespaces_work() -> bool {
    let work = probe();
    assert!(
        work || std::env::var_os("GOAT2_REQUIRE_USERNS").is_none(),
        "GOAT2_REQUIRE_USERNS is set and this system blocks user namespaces"
    );
    work
}

fn probe() -> bool {
    static WORK: LazyLock<bool> = LazyLock::new(|| {
        // SAFETY: infallible query.
        let map = format!("0 {} 1", unsafe { libc::geteuid() });
        let mut probe = Command::new("/bin/true");
        // SAFETY: only async-signal-safe calls on memory allocated before the fork.
        unsafe { probe.pre_exec(move || enter_user_namespace(&map)) };
        let works = probe.status().is_ok_and(|status| status.success());
        if !works {
            eprintln!("user namespaces are blocked here: checking the refusal instead");
        }
        works
    });
    *WORK
}

/// The launcher accepted a writable workspace: the program ran and printed `printed`. A host without user
/// namespaces must refuse instead, for that reason alone and before the program runs.
#[allow(dead_code)] // Not every test file that shares this module launches with it.
pub fn assert_ran_or_unprotectable(out: &Output, printed: &str, what: &str) {
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    if namespaces_work() {
        assert!(out.status.success(), "{what} must be allowed: {stderr}");
        assert_eq!(stdout, printed, "{what}");
        return;
    }
    assert!(
        !out.status.success() && stdout.is_empty(),
        "{what} cannot be protected here, so nothing may run (stdout={stdout:?})"
    );
    assert!(
        stderr.contains(STAGE) && !stderr.contains("invalid path"),
        "{what} must be refused only for lack of protection: {stderr}"
    );
}
