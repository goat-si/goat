//! Keeps the host's memory, which holds tokens and decrypted keys, out of crash dumps and away from other programs of
//! the same user.

/// Call it once when the host starts to serve. Programs the host starts are not affected on Linux. On macOS they
/// inherit the limit, which is already 0 there unless someone raised it.
pub fn keep_memory_private() -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    // SAFETY: sets a flag of this process, no memory is touched.
    let done = unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) };
    #[cfg(target_os = "macos")]
    let done = {
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: reads and lowers a limit of this process through a valid struct.
        unsafe {
            libc::getrlimit(libc::RLIMIT_CORE, &mut limit);
            limit.rlim_cur = 0;
            libc::setrlimit(libc::RLIMIT_CORE, &limit)
        }
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let done = 0;
    if done == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::os::fd::AsRawFd as _;

    #[test]
    fn no_dump_is_possible_and_the_host_can_still_reopen_its_own_files() {
        super::keep_memory_private().unwrap();
        // SAFETY: reads a flag of this process.
        let dumpable = || unsafe { libc::prctl(libc::PR_GET_DUMPABLE, 0, 0, 0, 0) };
        assert_eq!(dumpable(), 0);
        let file = tempfile::tempfile().unwrap();
        let own = format!("/proc/self/fd/{}", file.as_raw_fd());
        std::fs::File::open(&own).unwrap();
        std::fs::read_link(&own).unwrap();
        std::fs::read_to_string("/proc/self/mountinfo").unwrap();
        std::fs::read_to_string("/proc/self/cgroup").unwrap();

        // Another program of the same user is refused, and is an ordinary program itself.
        let look = format!(
            "cat /proc/{}/environ >/dev/null 2>&1 && exit 1; cat /proc/self/environ >/dev/null",
            std::process::id()
        );
        let status = std::process::Command::new("/bin/sh")
            .args(["-c", &look])
            .status();
        assert!(status.unwrap().success());
        // SAFETY: sets the flag back for the other tests of this process.
        unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 1, 0, 0, 0) };
    }
}
