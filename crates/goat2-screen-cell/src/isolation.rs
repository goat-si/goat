//! One-way OS restrictions for the dedicated, single-threaded screen-cell child.
//!
//! Call once after process boot, before reading or executing guest code. On any
//! error the caller must terminate the child; restrictions may be partially set.

use std::io;

/// Permanently restrict the current child process and prove that the restrictions hold. Never call in the host.
pub fn apply() -> io::Result<()> {
    platform::apply()
}

/// The variables the host's AppContainer spawn passes (`goat2-host-screen` `win_sandbox`
/// `build_cell_env_block`): `SystemRoot`, plus `LOCALAPPDATA`, `TEMP` and `TMP` inside the cell's
/// own per-spawn container folder, which `CreateProcessW` requires for an AppContainer launch.
/// Windows on arm64 adds `PROCESSOR_ARCHITECTURE` to every process itself.
const WINDOWS_ENV_ALLOWLIST: &[&str] = &[
    "SystemRoot",
    "LOCALAPPDATA",
    "TEMP",
    "TMP",
    #[cfg(target_arch = "aarch64")]
    "PROCESSOR_ARCHITECTURE",
];

/// Validates the Windows child environment allowlist ([WINDOWS_ENV_ALLOWLIST], case-insensitive).
/// Fail-closed on any unexpected variable.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn validate_windows_env_keys<'a>(
    keys: impl IntoIterator<Item = &'a str>,
) -> Result<(), String> {
    for key in keys {
        if !WINDOWS_ENV_ALLOWLIST
            .iter()
            .any(|allowed| key.eq_ignore_ascii_case(allowed))
        {
            return Err(format!("unexpected environment variable: {key}"));
        }
    }
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
macro_rules! macos_seatbelt_base {
    () => {
        "(version 1)\n\
(deny default)\n\
(deny network*)\n\
(deny process-exec)\n\
(deny process-fork)\n\
(allow signal (target self))\n\
(allow process-info* (target self))\n\
(allow sysctl-read\n\
  (sysctl-name-prefix \"hw.\")\n\
  (sysctl-name-prefix \"vm.\")\n\
  (sysctl-name-prefix \"machdep.\")\n\
  (sysctl-name \"kern.ostype\")\n\
  (sysctl-name \"kern.osrelease\")\n\
  (sysctl-name \"kern.osversion\")\n\
  (sysctl-name \"kern.osproductversion\")\n\
  (sysctl-name \"kern.boottime\")\n\
  (sysctl-name \"kern.clockrate\")\n\
  (sysctl-name \"kern.maxfiles\")\n\
  (sysctl-name \"kern.maxfilesperproc\")\n\
  (sysctl-name \"kern.usrstack\")\n\
  (sysctl-name \"kern.usrstack64\")\n\
  (sysctl-name \"kern.safeboot\")\n\
  (sysctl-name \"kern.hv_vmm_present\"))\n\
(allow file-read*\n\
  (literal \"/dev/null\")\n\
  (literal \"/dev/urandom\")\n\
  (literal \"/dev/random\")\n\
  (subpath \"/usr/lib\")\n\
  (subpath \"/System/Library/Frameworks\")\n\
  (subpath \"/System/Library/PrivateFrameworks\")\n\
  (subpath \"/System/Library/dyld\")\n\
  (subpath \"/System/Volumes/Preboot/Cryptexes/OS/usr/lib\")\n\
  (subpath \"/System/Volumes/Preboot/Cryptexes/OS/System/Library/dyld\"))\n\
(allow file-read-metadata\n\
  (literal \"/\")\n\
  (literal \"/usr\")\n\
  (literal \"/System\")\n\
  (literal \"/System/Library\")\n\
  (literal \"/dev\"))\n\
(allow file-map-executable\n\
  (subpath \"/usr/lib\")\n\
  (subpath \"/System/Library/Frameworks\")\n\
  (subpath \"/System/Library/PrivateFrameworks\")\n\
  (subpath \"/System/Library/dyld\")\n\
  (subpath \"/System/Volumes/Preboot/Cryptexes/OS/usr/lib\")\n\
  (subpath \"/System/Volumes/Preboot/Cryptexes/OS/System/Library/dyld\"))\n\
(allow file-write-data (literal \"/dev/null\"))\n"
    };
}

/// Returns the default-deny macOS Seatbelt profile for the screen-cell child.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn macos_seatbelt_profile(include_self_exe: bool) -> &'static str {
    if include_self_exe {
        concat!(
            macos_seatbelt_base!(),
            "(allow file-read* (literal (param \"SELF_EXE\")))\n\
(allow file-map-executable (literal (param \"SELF_EXE\")))\n"
        )
    } else {
        macos_seatbelt_base!()
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "isolation/verify.rs"]
mod verify;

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
        #[cfg(target_os = "macos")]
        let self_exe = resolve_self_exe().map_err(|e| step("resolve executable", e))?;
        close_extra_fds().map_err(|e| step("close descriptors", e))?;
        clear_environment().map_err(|e| step("clear environment", e))?;
        #[cfg(target_os = "linux")]
        limit(libc::RLIMIT_AS, ADDRESS_SPACE).map_err(|e| step("RLIMIT_AS", e))?;
        limit(libc::RLIMIT_CPU, CPU_SECONDS).map_err(|e| step("RLIMIT_CPU", e))?;
        #[cfg(target_os = "linux")]
        limit(libc::RLIMIT_NOFILE, 3).map_err(|e| step("RLIMIT_NOFILE", e))?;
        limit(libc::RLIMIT_NPROC, 0).map_err(|e| step("RLIMIT_NPROC", e))?;
        limit(libc::RLIMIT_CORE, 0).map_err(|e| step("RLIMIT_CORE", e))?;
        #[cfg(target_os = "linux")]
        clear_read_implies_exec().map_err(|e| step("personality", e))?;
        #[cfg(target_os = "macos")]
        install_policy(self_exe)?;
        #[cfg(target_os = "linux")]
        install_policy()?;
        super::verify::all().map_err(|e| step("self-check", e))?;
        // Last: with no free descriptor the probes could not tell the policy from this limit.
        #[cfg(target_os = "macos")]
        limit(libc::RLIMIT_NOFILE, 3).map_err(|e| step("RLIMIT_NOFILE", e))?;
        Ok(())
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

    /// An inherited READ_IMPLIES_EXEC personality makes the kernel add PROT_EXEC to every
    /// readable mapping after seccomp has checked the arguments, which would defeat the filter's
    /// executable memory rule. Clear it and read it back; mappings made before apply() keep
    /// their protection.
    #[cfg(target_os = "linux")]
    fn clear_read_implies_exec() -> io::Result<()> {
        const READ_IMPLIES_EXEC: libc::c_ulong = 0x0040_0000;
        const QUERY: libc::c_ulong = 0xffff_ffff;
        let current = unsafe { libc::personality(QUERY) };
        if current < 0 {
            return Err(io::Error::last_os_error());
        }
        let current = current as libc::c_ulong;
        if current & READ_IMPLIES_EXEC != 0
            && unsafe { libc::personality(current & !READ_IMPLIES_EXEC) } < 0
        {
            return Err(io::Error::last_os_error());
        }
        let after = unsafe { libc::personality(QUERY) };
        if after < 0 || after as libc::c_ulong & READ_IMPLIES_EXEC != 0 {
            return Err(io::Error::other("READ_IMPLIES_EXEC is still set"));
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn resolve_self_exe() -> io::Result<std::ffi::CString> {
        use std::os::unix::ffi::OsStrExt;
        let exe = std::fs::canonicalize(std::env::current_exe()?)?;
        std::ffi::CString::new(exe.as_os_str().as_bytes())
            .map_err(|_| io::Error::other("executable path contains NUL"))
    }

    #[cfg(target_os = "macos")]
    fn install_policy(self_exe: std::ffi::CString) -> io::Result<()> {
        use std::{ffi::CString, ptr};

        unsafe extern "C" {
            fn sandbox_init_with_parameters(
                profile: *const libc::c_char,
                flags: u64,
                parameters: *const *const libc::c_char,
                error: *mut *mut libc::c_char,
            ) -> libc::c_int;
            fn sandbox_free_error(error: *mut libc::c_char);
        }
        let mut error = ptr::null_mut();
        let profile = CString::new(super::macos_seatbelt_profile(true))
            .expect("static macOS Seatbelt profile contains no NUL byte");
        let params = [c"SELF_EXE".as_ptr(), self_exe.as_ptr(), ptr::null()];
        let rc = unsafe {
            sandbox_init_with_parameters(profile.as_ptr(), 0, params.as_ptr(), &mut error)
        };
        if rc != 0 {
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
        if !error.is_null() {
            unsafe { sandbox_free_error(error) };
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    mod linux {
        use std::io;

        const LD_W_ABS: u16 = 0x20;
        const JEQ_K: u16 = 0x15;
        const JSET_K: u16 = 0x45;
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
        fn jump_if_any_bit(k: u32, jt: u8, jf: u8) -> libc::sock_filter {
            libc::sock_filter {
                code: JSET_K,
                jt,
                jf,
                k,
            }
        }

        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        pub(super) fn install() -> io::Result<()> {
            // seccomp_data: nr at 0, arch at 4, args[i] at 16 + 8 * i. Check the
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
            // No executable memory after apply(): QuickJS interprets without a JIT and every
            // library is already mapped (open is denied anyway). mmap and mprotect both take
            // prot as args[2]; pkey_mprotect and remap_file_pages are not allowed at all, and
            // mremap keeps the existing protection.
            for nr in [libc::SYS_mmap, libc::SYS_mprotect] {
                filter.push(jump(nr as u32, 0, 4));
                filter.push(stmt(LD_W_ABS, 32));
                filter.push(jump_if_any_bit(libc::PROT_EXEC as u32, 0, 1));
                filter.push(stmt(RET_K, DENY));
                filter.push(stmt(RET_K, ALLOW));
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
                libc::SYS_munmap,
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
            // prctl(PR_SET_SECCOMP) filters only the calling thread. TSYNC installs the filter
            // on every thread of the process at once, or on none: a thread started before
            // apply() cannot keep running unfiltered. A positive result is the id of a thread
            // that could not be synchronized.
            let rc = unsafe {
                libc::syscall(
                    libc::SYS_seccomp,
                    libc::SECCOMP_SET_MODE_FILTER,
                    libc::SECCOMP_FILTER_FLAG_TSYNC,
                    &program,
                )
            };
            if rc != 0 {
                let reason = if rc > 0 {
                    io::Error::other("a thread could not be synchronized")
                } else {
                    io::Error::last_os_error()
                };
                return Err(io::Error::other(format!("seccomp: {reason}")));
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

/// The Windows rules the child checks, kept free of OS calls so every platform can test them.
///
/// The parent (goat2-host-screen win_sandbox: create_job_object, spawn_sandboxed) creates the
/// Job Object and the creation-time mitigations; the child verifies that job and never nests its
/// own, because Windows refuses a nested job whose hierarchy carries UI restrictions.
#[cfg(any(target_os = "windows", test))]
#[path = "isolation/windows_policy.rs"]
pub(crate) mod windows_policy;

#[cfg(all(target_os = "windows", test))]
#[allow(unused_imports)]
pub(crate) use platform::testing as windows_testing;

#[cfg(target_os = "windows")]
#[path = "isolation/windows.rs"]
mod platform;

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
mod platform {
    use std::io;
    pub(super) fn apply() -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "screen-cell OS isolation is unavailable on this platform",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::windows_policy::{self as policy, JobLimits, MitigationStep};
    use super::{macos_seatbelt_profile, validate_windows_env_keys};

    #[test]
    fn windows_job_policy_accepts_the_host_limits_and_stricter_ones() {
        assert_eq!(policy::check_job_limits(&JobLimits::required()), Ok(()));
        let mut stricter = JobLimits::required();
        stricter.process_memory_limit = 64 * 1024 * 1024;
        stricter.per_process_user_time_100ns = 10_000_000;
        // Extra flags (for example a job-wide memory limit, 0x200) are fine.
        stricter.limit_flags |= 0x200;
        assert_eq!(policy::check_job_limits(&stricter), Ok(()));
    }

    #[test]
    fn windows_job_policy_refuses_each_missing_or_looser_limit() {
        let base = JobLimits::required();
        let cases: [(&str, JobLimits); 13] = [
            (
                "breakaway",
                JobLimits {
                    limit_flags: base.limit_flags | policy::LIMIT_BREAKAWAY_OK,
                    ..base
                },
            ),
            (
                "breakaway",
                JobLimits {
                    limit_flags: base.limit_flags | policy::LIMIT_SILENT_BREAKAWAY_OK,
                    ..base
                },
            ),
            (
                "active process",
                JobLimits {
                    limit_flags: base.limit_flags & !policy::LIMIT_ACTIVE_PROCESS,
                    ..base
                },
            ),
            (
                "active process",
                JobLimits {
                    active_process_limit: 2,
                    ..base
                },
            ),
            (
                "memory",
                JobLimits {
                    limit_flags: base.limit_flags & !policy::LIMIT_PROCESS_MEMORY,
                    ..base
                },
            ),
            (
                "memory",
                JobLimits {
                    process_memory_limit: policy::MAX_PROCESS_MEMORY + 1,
                    ..base
                },
            ),
            (
                "memory",
                JobLimits {
                    process_memory_limit: 0,
                    ..base
                },
            ),
            (
                "CPU time",
                JobLimits {
                    limit_flags: base.limit_flags & !policy::LIMIT_PROCESS_TIME,
                    ..base
                },
            ),
            (
                "CPU time",
                JobLimits {
                    per_process_user_time_100ns: policy::MAX_PROCESS_TIME_100NS + 1,
                    ..base
                },
            ),
            (
                "CPU time",
                JobLimits {
                    per_process_user_time_100ns: 0,
                    ..base
                },
            ),
            (
                "unhandled exception",
                JobLimits {
                    limit_flags: base.limit_flags & !policy::LIMIT_DIE_ON_UNHANDLED_EXCEPTION,
                    ..base
                },
            ),
            (
                "kill the process",
                JobLimits {
                    limit_flags: base.limit_flags & !policy::LIMIT_KILL_ON_JOB_CLOSE,
                    ..base
                },
            ),
            (
                "active process",
                JobLimits {
                    active_process_limit: 0,
                    ..base
                },
            ),
        ];
        for (want, limits) in cases {
            let err = policy::check_job_limits(&limits).expect_err(want);
            assert!(err.contains(want), "{want}: {err}");
        }
        assert!(policy::check_job_limits(&JobLimits::default()).is_err());
    }

    #[test]
    fn windows_job_policy_needs_every_ui_limit() {
        assert_eq!(policy::check_ui_limits(0xFF), Ok(()));
        assert_eq!(policy::check_ui_limits(0x1FF), Ok(()));
        for missing in 0..8 {
            let err = policy::check_ui_limits(0xFF & !(1 << missing)).unwrap_err();
            assert!(err.contains(&format!("{:#x}", 1u32 << missing)), "{err}");
        }
        assert!(policy::check_ui_limits(0).is_err());
    }

    #[test]
    fn windows_mitigation_steps_enable_what_is_missing_and_refuse_opt_outs() {
        assert_eq!(
            policy::dynamic_code_step(0),
            Ok(MitigationStep::Enable(policy::PROHIBIT_DYNAMIC_CODE))
        );
        assert_eq!(
            policy::dynamic_code_step(policy::PROHIBIT_DYNAMIC_CODE),
            Ok(MitigationStep::Active)
        );
        for opt_out in [
            policy::DYNAMIC_CODE_ALLOW_THREAD_OPT_OUT,
            policy::DYNAMIC_CODE_ALLOW_REMOTE_DOWNGRADE,
        ] {
            assert!(policy::dynamic_code_step(policy::PROHIBIT_DYNAMIC_CODE | opt_out).is_err());
            assert!(policy::dynamic_code_step(opt_out).is_err());
        }

        let strict = policy::RAISE_ON_INVALID_HANDLE | policy::HANDLE_EXCEPTIONS_PERMANENT;
        assert_eq!(policy::strict_handle_step(strict), MitigationStep::Active);
        assert_eq!(
            policy::strict_handle_step(0),
            MitigationStep::Enable(strict)
        );
        assert_eq!(
            policy::strict_handle_step(policy::RAISE_ON_INVALID_HANDLE),
            MitigationStep::Enable(strict)
        );

        assert_eq!(policy::extension_point_step(1), MitigationStep::Active);
        assert_eq!(
            policy::extension_point_step(0),
            MitigationStep::Enable(policy::DISABLE_EXTENSION_POINTS)
        );

        assert_eq!(
            policy::check_child_process(policy::NO_CHILD_PROCESS_CREATION),
            Ok(())
        );
        assert!(policy::check_child_process(0).is_err());
        // Audit-only (bit 1) does not restrict anything.
        assert!(policy::check_child_process(1 << 1).is_err());
        assert!(
            policy::check_child_process(
                policy::NO_CHILD_PROCESS_CREATION | policy::ALLOW_SECURE_PROCESS_CREATION
            )
            .is_err()
        );
    }

    fn wide_block(entries: &[&str]) -> Vec<u16> {
        let mut block = Vec::new();
        for entry in entries {
            block.extend(entry.encode_utf16());
            block.push(0);
        }
        block.push(0);
        block
    }

    #[test]
    fn windows_env_block_names_parse_the_host_block_and_hidden_drive_entries() {
        assert_eq!(policy::env_block_names(&[0, 0]), Ok(vec![]));
        assert_eq!(policy::env_block_names(&[0]), Ok(vec![]));
        let block = wide_block(&[
            r"LOCALAPPDATA=C:\Users\u\AppData\Local\Packages\x\AC",
            r"SystemRoot=C:\Windows",
            "TEMP=a=b",
            "TMP=",
            r"=C:=C:\Windows\System32",
            "NOVALUE",
        ]);
        assert_eq!(
            policy::env_block_names(&block).unwrap(),
            [
                "LOCALAPPDATA",
                "SystemRoot",
                "TEMP",
                "TMP",
                "=C:",
                "NOVALUE"
            ]
        );
        // The hidden drive entry and any other name fail the allowlist.
        let names = policy::env_block_names(&block).unwrap();
        assert!(validate_windows_env_keys(names.iter().map(String::as_str)).is_err());
        assert!(validate_windows_env_keys(names[..4].iter().map(String::as_str)).is_ok());
    }

    #[test]
    fn windows_env_block_names_fail_closed_on_bad_input() {
        // No terminating empty entry.
        let mut open: Vec<u16> = "A=1".encode_utf16().collect();
        assert!(policy::env_block_names(&open).is_err());
        open.push(0);
        assert!(policy::env_block_names(&open).is_err());
        // An unpaired surrogate in a name.
        let mut bad = vec![0xD800u16];
        bad.extend("=1".encode_utf16());
        bad.extend([0, 0]);
        assert!(policy::env_block_names(&bad).is_err());
    }

    #[test]
    fn windows_env_allowlist_accepts_empty_and_the_container_variables_case_insensitively() {
        assert!(validate_windows_env_keys(std::iter::empty()).is_ok());
        assert!(validate_windows_env_keys(["SystemRoot"]).is_ok());
        assert!(validate_windows_env_keys(["SYSTEMROOT"]).is_ok());
        assert!(validate_windows_env_keys(["systemroot"]).is_ok());
        assert!(validate_windows_env_keys(["LOCALAPPDATA", "SystemRoot", "TEMP", "TMP"]).is_ok());
        assert!(validate_windows_env_keys(["LocalAppData", "temp", "tmp"]).is_ok());
    }

    #[test]
    fn windows_env_allowlist_rejects_unexpected_keys() {
        for bad in [
            vec!["PATH"],
            vec!["SystemRoot", "USERPROFILE"],
            vec!["SystemRoot", "APPDATA"],
            vec!["TEMP", "TMPDIR"],
            vec![""],
            vec!["SystemRoot "],
        ] {
            let err = validate_windows_env_keys(bad.iter().copied())
                .expect_err("unexpected env key must fail closed");
            assert!(err.contains("unexpected environment variable"), "{err}");
        }
    }

    fn assert_balanced_parens(text: &str) {
        let mut depth: i32 = 0;
        let mut in_string = false;
        for ch in text.chars() {
            if ch == '"' {
                in_string = !in_string;
                continue;
            }
            if in_string {
                continue;
            }
            if ch == '(' {
                depth += 1;
            } else if ch == ')' {
                depth -= 1;
                assert!(depth >= 0, "unmatched closing paren in profile");
            }
        }
        assert!(!in_string, "unterminated string literal in profile");
        assert_eq!(depth, 0, "unclosed parens in profile");
    }

    #[test]
    fn macos_seatbelt_profile_is_default_deny_and_forbids_sensitive_reads() {
        for include_self_exe in [false, true] {
            let profile = macos_seatbelt_profile(include_self_exe);
            assert!(
                profile.starts_with("(version 1)\n(deny default)\n"),
                "profile must start with version 1 and deny default: {profile}"
            );
            assert!(
                !profile.contains("(allow default)"),
                "profile must never allow default"
            );
            assert!(profile.contains("(deny network*)"));
            assert!(profile.contains("(deny process-exec)"));
            assert!(profile.contains("(deny process-fork)"));
            assert!(profile.contains("(subpath \"/System/Library/dyld\")"));
            assert!(
                !profile.contains("/System/Library/Dyld"),
                "Seatbelt paths are case-sensitive; dyld must be lowercase"
            );
            for forbidden in [
                "/Users",
                "/home",
                "/etc",
                "/tmp",
                "/var",
                "kern.proc",
                "(allow file-read*)",
            ] {
                assert!(
                    !profile.contains(forbidden),
                    "profile must never allow {forbidden}"
                );
            }
            if include_self_exe {
                assert!(profile.contains("(allow file-read* (literal (param \"SELF_EXE\")))"));
                assert!(
                    profile.contains("(allow file-map-executable (literal (param \"SELF_EXE\")))")
                );
            } else {
                assert!(!profile.contains("SELF_EXE"));
            }
            assert_balanced_parens(profile);
            assert!(
                std::ffi::CString::new(profile).is_ok(),
                "profile must contain no interior NUL bytes"
            );
        }
    }
}
