//! One-way OS restrictions for the dedicated, single-threaded screen-cell child.
//!
//! Call once after process boot, before reading or executing guest code. On any
//! error the caller must terminate the child; restrictions may be partially set.

use std::io;

/// Permanently restrict the current child process. Never call in the host.
pub fn apply() -> io::Result<()> {
    platform::apply()
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod platform {
    use std::io;

    // Includes native code and allocator overhead in addition to the 16 MiB JS heap.
    #[cfg(target_os = "linux")]
    const ADDRESS_SPACE: libc::rlim_t = 512 * 1024 * 1024;
    // Cumulative CPU time for the lifetime of the child, not a per-cell deadline.
    const CPU_SECONDS: libc::rlim_t = 60;

    #[cfg(target_os = "linux")]
    type Resource = libc::__rlimit_resource_t;
    #[cfg(target_os = "macos")]
    type Resource = libc::c_int;

    fn limit(resource: Resource, value: libc::rlim_t) -> io::Result<()> {
        let mut current = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // Never raise an inherited limit, including its hard limit.
        if unsafe { libc::getrlimit(resource, &mut current) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let hard = current.rlim_max.min(value);
        let limits = libc::rlimit {
            rlim_cur: current.rlim_cur.min(hard),
            rlim_max: hard,
        };
        if unsafe { libc::setrlimit(resource, &limits) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn apply() -> io::Result<()> {
        // This must happen in a single-threaded process: environment mutation and
        // descriptor closing are process-wide, while Linux seccomp is per-thread.
        let step = |name, error| io::Error::other(format!("{name}: {error}"));
        close_extra_fds().map_err(|e| step("close descriptors", e))?;
        clear_environment().map_err(|e| step("clear environment", e))?;
        #[cfg(target_os = "linux")]
        limit(libc::RLIMIT_AS, ADDRESS_SPACE).map_err(|e| step("RLIMIT_AS", e))?;
        limit(libc::RLIMIT_CPU, CPU_SECONDS).map_err(|e| step("RLIMIT_CPU", e))?;
        limit(libc::RLIMIT_NOFILE, 3).map_err(|e| step("RLIMIT_NOFILE", e))?;
        limit(libc::RLIMIT_NPROC, 0).map_err(|e| step("RLIMIT_NPROC", e))?;
        limit(libc::RLIMIT_CORE, 0).map_err(|e| step("RLIMIT_CORE", e))?;
        install_policy()
    }

    #[cfg(target_os = "linux")]
    fn close_extra_fds() -> io::Result<()> {
        // close_range closes descriptors above even a previously lowered rlimit.
        if unsafe { libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 0u32) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn close_extra_fds() -> io::Result<()> {
        // Enumerate actual descriptors, including those above a lowered rlimit.
        let pid = unsafe { libc::getpid() };
        let needed =
            unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
        if needed <= 0 {
            return Err(io::Error::last_os_error());
        }
        let count = needed as usize / std::mem::size_of::<libc::proc_fdinfo>() + 32;
        let mut fds: Vec<libc::proc_fdinfo> = Vec::with_capacity(count);
        let size = i32::try_from(count * std::mem::size_of::<libc::proc_fdinfo>())
            .map_err(|_| io::Error::other("descriptor list too large"))?;
        let read = unsafe {
            libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, fds.as_mut_ptr().cast(), size)
        };
        if read <= 0
            || read >= size
            || !(read as usize).is_multiple_of(std::mem::size_of::<libc::proc_fdinfo>())
        {
            return Err(io::Error::other(
                "cannot enumerate all inherited descriptors",
            ));
        }
        unsafe { fds.set_len(read as usize / std::mem::size_of::<libc::proc_fdinfo>()) };
        for fd in fds {
            if fd.proc_fd >= 3 && unsafe { libc::close(fd.proc_fd) } != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn clear_environment() -> io::Result<()> {
        if unsafe { libc::clearenv() } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn clear_environment() -> io::Result<()> {
        unsafe extern "C" {
            fn _NSGetEnviron() -> *mut *mut *mut libc::c_char;
        }
        static mut EMPTY: [*mut libc::c_char; 1] = [std::ptr::null_mut()];
        let environ = unsafe { _NSGetEnviron() };
        if environ.is_null() {
            return Err(io::Error::other("cannot access process environment"));
        }
        unsafe { *environ = std::ptr::addr_of_mut!(EMPTY).cast() };
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn install_policy() -> io::Result<()> {
        linux::install()
    }

    #[cfg(target_os = "macos")]
    fn install_policy() -> io::Result<()> {
        unsafe extern "C" {
            fn sandbox_init(
                profile: *const libc::c_char,
                flags: u64,
                error: *mut *mut libc::c_char,
            ) -> libc::c_int;
            fn sandbox_free_error(error: *mut libc::c_char);
        }
        // Reads remain permitted on macOS. Native guest code must not be exposed.
        let profile = c"(version 1) (allow default) (deny network*) (deny file-write*) (deny process-exec) (deny process-fork)";
        let mut error = std::ptr::null_mut();
        if unsafe { sandbox_init(profile.as_ptr(), 0, &mut error) } != 0 {
            let message = if error.is_null() {
                "sandbox_init failed".into()
            } else {
                let message = unsafe { std::ffi::CStr::from_ptr(error) }
                    .to_string_lossy()
                    .into_owned();
                unsafe { sandbox_free_error(error) };
                message
            };
            return Err(io::Error::other(format!("sandbox_init: {message}")));
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    mod linux {
        use std::io;

        const LD_W_ABS: u16 = 0x20;
        const JEQ_K: u16 = 0x15;
        const RET_K: u16 = 0x06;
        const ALLOW: u32 = 0x7fff_0000;
        const DENY: u32 = 0x0005_0000 | libc::EPERM as u32;
        const KILL: u32 = 0x8000_0000;
        #[cfg(target_arch = "x86_64")]
        const ARCH: u32 = 0xc000_003e;
        #[cfg(target_arch = "aarch64")]
        const ARCH: u32 = 0xc000_00b7;

        fn stmt(code: u16, k: u32) -> libc::sock_filter {
            libc::sock_filter {
                code,
                jt: 0,
                jf: 0,
                k,
            }
        }
        fn jump(k: u32, jt: u8, jf: u8) -> libc::sock_filter {
            libc::sock_filter {
                code: JEQ_K,
                jt,
                jf,
                k,
            }
        }

        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        pub(super) fn install() -> io::Result<()> {
            // seccomp_data: nr at 0, arch at 4, args[0] at 16. Check the
            // architecture first; unmatched syscalls get EPERM, never an allow.
            let mut filter = vec![
                stmt(LD_W_ABS, 4),
                jump(ARCH, 1, 0),
                stmt(RET_K, KILL),
                stmt(LD_W_ABS, 0),
            ];
            // Only read stdin and write stdout/stderr. Ignore high argument bits:
            // Linux fd arguments are int, and the kernel truncates them likewise.
            for (nr, fds) in [
                (libc::SYS_read, &[0u32][..]),
                (libc::SYS_write, &[1u32, 2][..]),
            ] {
                filter.push(jump(nr as u32, 0, (fds.len() * 2 + 2) as u8));
                filter.push(stmt(LD_W_ABS, 16));
                for fd in fds {
                    filter.push(jump(*fd, 0, 1));
                    filter.push(stmt(RET_K, ALLOW));
                }
                filter.push(stmt(RET_K, DENY));
            }
            // The protocol waits on stdin without blocking past a cell deadline.
            // No descriptor other than stdio remains available at this point.
            #[cfg(target_arch = "x86_64")]
            {
                filter.push(jump(libc::SYS_poll as u32, 0, 1));
                filter.push(stmt(RET_K, ALLOW));
            }
            for nr in [
                libc::SYS_ppoll,
                libc::SYS_mmap,
                libc::SYS_munmap,
                libc::SYS_mprotect,
                libc::SYS_brk,
                libc::SYS_mremap,
                libc::SYS_madvise,
                libc::SYS_futex,
                libc::SYS_getrandom,
                libc::SYS_clock_gettime,
                libc::SYS_clock_nanosleep,
                libc::SYS_nanosleep,
                libc::SYS_rt_sigaction,
                libc::SYS_rt_sigprocmask,
                libc::SYS_rt_sigreturn,
                libc::SYS_sigaltstack,
                libc::SYS_exit,
                libc::SYS_exit_group,
            ] {
                filter.push(jump(nr as u32, 0, 1));
                filter.push(stmt(RET_K, ALLOW));
            }
            filter.push(stmt(RET_K, DENY));
            let program = libc::sock_fprog {
                len: filter.len() as u16,
                filter: filter.as_mut_ptr(),
            };
            if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
                return Err(io::Error::other(format!(
                    "no_new_privs: {}",
                    io::Error::last_os_error()
                )));
            }
            if unsafe { libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &program) }
                != 0
            {
                return Err(io::Error::other(format!(
                    "seccomp: {}",
                    io::Error::last_os_error()
                )));
            }
            Ok(())
        }

        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        pub(super) fn install() -> io::Result<()> {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "unsupported seccomp architecture",
            ))
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod platform {
    use std::io;
    pub(super) fn apply() -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "screen-cell OS isolation is unavailable on this platform",
        ))
    }
}
