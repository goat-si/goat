//! One-way OS restrictions for the dedicated, single-threaded screen-cell child.
//!
//! Call once after process boot, before reading or executing guest code. On any
//! error the caller must terminate the child; restrictions may be partially set.

use std::io;

/// Permanently restrict the current child process. Never call in the host.
pub fn apply() -> io::Result<()> {
    platform::apply()
}

/// The variables the host's AppContainer spawn passes (`goat2-host-screen` `win_sandbox`
/// `build_cell_env_block`): `SystemRoot`, plus `LOCALAPPDATA`, `TEMP` and `TMP` inside the cell's
/// own per-spawn container folder, which `CreateProcessW` requires for an AppContainer launch.
const WINDOWS_ENV_ALLOWLIST: [&str; 4] = ["SystemRoot", "LOCALAPPDATA", "TEMP", "TMP"];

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
        limit(libc::RLIMIT_NOFILE, 3).map_err(|e| step("RLIMIT_NOFILE", e))?;
        limit(libc::RLIMIT_NPROC, 0).map_err(|e| step("RLIMIT_NPROC", e))?;
        limit(libc::RLIMIT_CORE, 0).map_err(|e| step("RLIMIT_CORE", e))?;
        #[cfg(target_os = "macos")]
        {
            install_policy(self_exe)
        }
        #[cfg(target_os = "linux")]
        {
            install_policy()
        }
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

/// The Windows rules the child checks, kept free of OS calls so every platform can test them.
///
/// The parent (goat2-host-screen win_sandbox: create_job_object, spawn_sandboxed) creates the
/// Job Object and the creation-time mitigations; the child verifies that job and never nests its
/// own, because Windows refuses a nested job whose hierarchy carries UI restrictions.
#[cfg(any(target_os = "windows", test))]
pub(crate) mod windows_policy {
    // winnt.h JOB_OBJECT_LIMIT_* and JOB_OBJECT_UILIMIT_ALL.
    pub const LIMIT_PROCESS_TIME: u32 = 0x0000_0002;
    pub const LIMIT_ACTIVE_PROCESS: u32 = 0x0000_0008;
    pub const LIMIT_PROCESS_MEMORY: u32 = 0x0000_0100;
    pub const LIMIT_DIE_ON_UNHANDLED_EXCEPTION: u32 = 0x0000_0400;
    pub const LIMIT_BREAKAWAY_OK: u32 = 0x0000_0800;
    pub const LIMIT_SILENT_BREAKAWAY_OK: u32 = 0x0000_1000;
    pub const UILIMIT_ALL: u32 = 0x0000_00FF;

    /// Per-process memory ceiling, as the Linux address-space limit.
    pub const MAX_PROCESS_MEMORY: usize = 512 * 1024 * 1024;
    /// Cumulative user-mode CPU time for the child's lifetime, in 100 ns units (60 s).
    pub const MAX_PROCESS_TIME_100NS: i64 = 60 * 10_000_000;

    // PROCESS_MITIGATION_*_POLICY flag words (winnt.h).
    pub const PROHIBIT_DYNAMIC_CODE: u32 = 1 << 0;
    pub const DYNAMIC_CODE_ALLOW_THREAD_OPT_OUT: u32 = 1 << 1;
    pub const DYNAMIC_CODE_ALLOW_REMOTE_DOWNGRADE: u32 = 1 << 2;
    pub const RAISE_ON_INVALID_HANDLE: u32 = 1 << 0;
    pub const HANDLE_EXCEPTIONS_PERMANENT: u32 = 1 << 1;
    pub const DISABLE_EXTENSION_POINTS: u32 = 1 << 0;
    pub const NO_CHILD_PROCESS_CREATION: u32 = 1 << 0;
    pub const ALLOW_SECURE_PROCESS_CREATION: u32 = 1 << 2;

    /// The limits read from JOBOBJECT_EXTENDED_LIMIT_INFORMATION.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct JobLimits {
        pub limit_flags: u32,
        pub active_process_limit: u32,
        pub per_process_user_time_100ns: i64,
        pub process_memory_limit: usize,
    }

    impl JobLimits {
        /// The limits goat2-host-screen sets on the cell's job.
        #[cfg(test)]
        pub const fn required() -> Self {
            Self {
                limit_flags: LIMIT_ACTIVE_PROCESS
                    | LIMIT_PROCESS_MEMORY
                    | LIMIT_PROCESS_TIME
                    | LIMIT_DIE_ON_UNHANDLED_EXCEPTION,
                active_process_limit: 1,
                per_process_user_time_100ns: MAX_PROCESS_TIME_100NS,
                process_memory_limit: MAX_PROCESS_MEMORY,
            }
        }
    }

    /// Accepts the job when every required limit is set and at least as strict; refuses any
    /// breakaway permission.
    pub fn check_job_limits(limits: &JobLimits) -> Result<(), String> {
        let flags = limits.limit_flags;
        if flags & (LIMIT_BREAKAWAY_OK | LIMIT_SILENT_BREAKAWAY_OK) != 0 {
            return Err("job allows breakaway".into());
        }
        if flags & LIMIT_ACTIVE_PROCESS == 0 || limits.active_process_limit > 1 {
            return Err(format!(
                "active process limit must be 1, found {}",
                if flags & LIMIT_ACTIVE_PROCESS == 0 {
                    "none".to_owned()
                } else {
                    limits.active_process_limit.to_string()
                }
            ));
        }
        if flags & LIMIT_PROCESS_MEMORY == 0
            || limits.process_memory_limit == 0
            || limits.process_memory_limit > MAX_PROCESS_MEMORY
        {
            return Err(format!(
                "process memory limit must be at most {MAX_PROCESS_MEMORY} bytes"
            ));
        }
        if flags & LIMIT_PROCESS_TIME == 0
            || limits.per_process_user_time_100ns <= 0
            || limits.per_process_user_time_100ns > MAX_PROCESS_TIME_100NS
        {
            return Err("process CPU time limit must be at most 60 s".into());
        }
        if flags & LIMIT_DIE_ON_UNHANDLED_EXCEPTION == 0 {
            return Err("job must end the process on an unhandled exception".into());
        }
        Ok(())
    }

    /// Accepts the job's UI restrictions when all eight JOB_OBJECT_UILIMIT_* flags are set.
    pub fn check_ui_limits(restrictions: u32) -> Result<(), String> {
        if restrictions & UILIMIT_ALL != UILIMIT_ALL {
            return Err(format!(
                "UI restrictions {restrictions:#x} lack {:#x}",
                UILIMIT_ALL & !restrictions
            ));
        }
        Ok(())
    }

    /// What to do about one mitigation policy that may still be turned on at runtime.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum MitigationStep {
        Active,
        Enable(u32),
    }

    /// ProhibitDynamicCode, with no per-thread opt-out or remote downgrade (QuickJS has no JIT).
    pub fn dynamic_code_step(flags: u32) -> Result<MitigationStep, String> {
        if flags & (DYNAMIC_CODE_ALLOW_THREAD_OPT_OUT | DYNAMIC_CODE_ALLOW_REMOTE_DOWNGRADE) != 0 {
            return Err(format!("dynamic code policy {flags:#x} allows an opt-out"));
        }
        Ok(if flags & PROHIBIT_DYNAMIC_CODE != 0 {
            MitigationStep::Active
        } else {
            MitigationStep::Enable(PROHIBIT_DYNAMIC_CODE)
        })
    }

    /// Invalid handle use raises an exception, permanently.
    pub fn strict_handle_step(flags: u32) -> MitigationStep {
        let want = RAISE_ON_INVALID_HANDLE | HANDLE_EXCEPTIONS_PERMANENT;
        if flags & want == want {
            MitigationStep::Active
        } else {
            MitigationStep::Enable(want)
        }
    }

    /// Legacy extension points (AppInit DLLs, Winsock layered providers) stay disabled.
    pub fn extension_point_step(flags: u32) -> MitigationStep {
        if flags & DISABLE_EXTENSION_POINTS != 0 {
            MitigationStep::Active
        } else {
            MitigationStep::Enable(DISABLE_EXTENSION_POINTS)
        }
    }

    /// The child-process policy is set at process creation (SetProcessMitigationPolicy does not
    /// document it), so the child only verifies it.
    pub fn check_child_process(flags: u32) -> Result<(), String> {
        if flags & NO_CHILD_PROCESS_CREATION == 0 {
            return Err("child process creation is not restricted".into());
        }
        if flags & ALLOW_SECURE_PROCESS_CREATION != 0 {
            return Err("child process policy allows secure processes".into());
        }
        Ok(())
    }

    /// Variable names in a GetEnvironmentStringsW block (NAME=value entries, each NUL-terminated,
    /// the block ending with an empty entry). A name may start with '=' (the per-drive working
    /// directories, "=C:=C:\\..."), so the separator is the first '=' after the first unit.
    pub fn env_block_names(block: &[u16]) -> Result<Vec<String>, String> {
        let mut names = Vec::new();
        let mut pos = 0;
        loop {
            match block.get(pos) {
                None => return Err("environment block is not terminated".into()),
                Some(0) => return Ok(names),
                Some(_) => {}
            }
            let Some(len) = block[pos..].iter().position(|&unit| unit == 0) else {
                return Err("environment block is not terminated".into());
            };
            let entry = &block[pos..pos + len];
            pos += len + 1;
            let end = entry
                .iter()
                .skip(1)
                .position(|&unit| unit == u16::from(b'='))
                .map_or(entry.len(), |pos| pos + 1);
            names.push(
                String::from_utf16(&entry[..end])
                    .map_err(|_| "environment variable name is not valid UTF-16".to_owned())?,
            );
        }
    }
}

#[cfg(all(target_os = "windows", test))]
#[allow(unused_imports)]
pub(crate) use platform::testing as windows_testing;

#[cfg(target_os = "windows")]
mod platform {
    use super::windows_policy::{self as policy, JobLimits, MitigationStep};
    use std::{ffi::c_void, io, mem::size_of, ptr};

    type Handle = *mut c_void;
    type Bool = i32;

    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_IS_APP_CONTAINER: i32 = 29;
    const TOKEN_CAPABILITIES: i32 = 30;

    // PROCESS_MITIGATION_POLICY.
    const PROCESS_DYNAMIC_CODE_POLICY: i32 = 2;
    const PROCESS_STRICT_HANDLE_CHECK_POLICY: i32 = 3;
    const PROCESS_EXTENSION_POINT_DISABLE_POLICY: i32 = 6;
    const PROCESS_SIGNATURE_POLICY: i32 = 8;
    const PROCESS_IMAGE_LOAD_POLICY: i32 = 10;
    const PROCESS_CHILD_PROCESS_POLICY: i32 = 13;

    const PREFER_SYSTEM32_IMAGES: u32 = 1 << 2;
    const MICROSOFT_SIGNED_ONLY: u32 = 1 << 0;

    // JOBOBJECTINFOCLASS.
    const JOB_OBJECT_BASIC_UI_RESTRICTIONS: i32 = 4;
    const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: i32 = 9;

    // PROCESSINFOCLASS ProcessBasicInformation, and ProcessHandleInformation (Windows 8 and later).
    const PROCESS_BASIC_INFORMATION: u32 = 0;
    const PROCESS_HANDLE_INFORMATION: u32 = 51;
    const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004_u32 as i32;
    const STATUS_BUFFER_TOO_SMALL: i32 = 0xC000_0023_u32 as i32;
    const OBJ_INHERIT: u32 = 0x0000_0002;
    const HANDLE_FLAG_INHERIT: u32 = 0x0000_0001;
    const STD_INPUT_HANDLE: u32 = -10i32 as u32;
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    const STD_ERROR_HANDLE: u32 = -12i32 as u32;
    const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;

    #[repr(C)]
    struct JobBasicLimitInformation {
        per_process_user_time_limit: i64,
        per_job_user_time_limit: i64,
        limit_flags: u32,
        minimum_working_set_size: usize,
        maximum_working_set_size: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    #[repr(C)]
    struct JobExtendedLimitInformation {
        basic: JobBasicLimitInformation,
        io_counters: [u64; 6],
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory_used: usize,
        peak_job_memory_used: usize,
    }

    #[cfg(target_pointer_width = "64")]
    const _: () = assert!(size_of::<JobExtendedLimitInformation>() == 144);

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct HandleTableEntry {
        handle_value: Handle,
        handle_count: usize,
        pointer_count: usize,
        granted_access: u32,
        object_type_index: u32,
        handle_attributes: u32,
        reserved: u32,
    }

    #[cfg(target_pointer_width = "64")]
    const _: () = assert!(size_of::<HandleTableEntry>() == 40);

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> Handle;
        fn CloseHandle(h_object: Handle) -> Bool;
        fn IsProcessInJob(process_handle: Handle, job_handle: Handle, result: *mut Bool) -> Bool;
        fn QueryInformationJobObject(
            h_job: Handle,
            info_class: i32,
            info: *mut c_void,
            info_length: u32,
            return_length: *mut u32,
        ) -> Bool;
        fn GetProcessMitigationPolicy(
            h_process: Handle,
            mitigation_policy: i32,
            lp_buffer: *mut c_void,
            dw_length: usize,
        ) -> Bool;
        fn SetProcessMitigationPolicy(
            mitigation_policy: i32,
            lp_buffer: *const c_void,
            dw_length: usize,
        ) -> Bool;
        fn GetEnvironmentStringsW() -> *mut u16;
        fn FreeEnvironmentStringsW(block: *mut u16) -> Bool;
        fn SetEnvironmentVariableW(name: *const u16, value: *const u16) -> Bool;
        fn GetStdHandle(std_handle: u32) -> Handle;
        fn SetHandleInformation(h_object: Handle, mask: u32, flags: u32) -> Bool;
    }

    #[link(name = "ntdll", kind = "raw-dylib")]
    unsafe extern "system" {
        fn NtQueryInformationProcess(
            process_handle: Handle,
            info_class: u32,
            info: *mut c_void,
            info_length: u32,
            return_length: *mut u32,
        ) -> i32;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(
            process_handle: Handle,
            desired_access: u32,
            token_handle: *mut Handle,
        ) -> Bool;
        fn GetTokenInformation(
            token_handle: Handle,
            token_information_class: i32,
            token_information: *mut c_void,
            token_information_length: u32,
            return_length: *mut u32,
        ) -> Bool;
    }

    struct OwnedHandle(Handle);

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    fn os_error(call: &str) -> io::Error {
        io::Error::other(format!("{call}: {}", io::Error::last_os_error()))
    }

    /// The names in this process's environment block.
    fn environment_names() -> io::Result<Vec<String>> {
        let block = unsafe { GetEnvironmentStringsW() };
        if block.is_null() {
            return Err(os_error("GetEnvironmentStringsW"));
        }
        // SAFETY: the block is a sequence of NUL-terminated entries ending with an empty one;
        // the scan stops at that empty entry, and the slice covers it.
        let len = unsafe {
            let mut pos = 0usize;
            while *block.add(pos) != 0 {
                while *block.add(pos) != 0 {
                    pos += 1;
                }
                pos += 1;
            }
            pos + 1
        };
        let names = policy::env_block_names(unsafe { std::slice::from_raw_parts(block, len) });
        unsafe { FreeEnvironmentStringsW(block) };
        names.map_err(io::Error::other)
    }

    /// Checks the environment against the allowlist (nothing else may have reached the child),
    /// then deletes every variable and fails unless the block is empty afterwards.
    pub(super) fn clear_environment() -> io::Result<()> {
        let names = environment_names()?;
        super::validate_windows_env_keys(names.iter().map(String::as_str))
            .map_err(io::Error::other)?;
        for name in &names {
            let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            if unsafe { SetEnvironmentVariableW(wide.as_ptr(), ptr::null()) } == 0 {
                return Err(os_error("SetEnvironmentVariableW"));
            }
        }
        let left = environment_names()?;
        if !left.is_empty() {
            return Err(io::Error::other(format!(
                "{} variables remain after clearing",
                left.len()
            )));
        }
        Ok(())
    }

    fn verify_token(process: Handle) -> io::Result<()> {
        let mut raw_token: Handle = ptr::null_mut();
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut raw_token) } == 0
            || raw_token.is_null()
        {
            return Err(os_error("OpenProcessToken"));
        }
        let token = OwnedHandle(raw_token);

        let mut is_app_container: u32 = 0;
        let mut returned: u32 = 0;
        if unsafe {
            GetTokenInformation(
                token.0,
                TOKEN_IS_APP_CONTAINER,
                (&mut is_app_container as *mut u32).cast(),
                size_of::<u32>() as u32,
                &mut returned,
            )
        } == 0
        {
            return Err(os_error("TokenIsAppContainer"));
        }
        if is_app_container != 1 {
            return Err(io::Error::other(
                "TokenIsAppContainer: child process is not running inside an AppContainer",
            ));
        }

        let mut needed: u32 = 0;
        unsafe {
            GetTokenInformation(token.0, TOKEN_CAPABILITIES, ptr::null_mut(), 0, &mut needed);
        }
        if needed < size_of::<u32>() as u32 {
            return Err(os_error("TokenCapabilities"));
        }
        let mut buf = vec![0u64; (needed as usize).div_ceil(size_of::<u64>())];
        let mut actual: u32 = 0;
        if unsafe {
            GetTokenInformation(
                token.0,
                TOKEN_CAPABILITIES,
                buf.as_mut_ptr().cast(),
                (buf.len() * size_of::<u64>()) as u32,
                &mut actual,
            )
        } == 0
        {
            return Err(os_error("TokenCapabilities"));
        }
        let group_count = u32::from_ne_bytes(
            buf[0].to_ne_bytes()[..size_of::<u32>()]
                .try_into()
                .expect("u32 slice"),
        );
        if group_count != 0 {
            return Err(io::Error::other(format!(
                "TokenCapabilities: expected 0 capabilities, found {group_count}"
            )));
        }
        Ok(())
    }

    /// The limits of the job this process runs in (the innermost one when nested).
    fn job_limits() -> io::Result<JobLimits> {
        // SAFETY: plain-data struct; a null job handle queries the calling process's job.
        let mut info: JobExtendedLimitInformation = unsafe { std::mem::zeroed() };
        if unsafe {
            QueryInformationJobObject(
                ptr::null_mut(),
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                (&mut info as *mut JobExtendedLimitInformation).cast(),
                size_of::<JobExtendedLimitInformation>() as u32,
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(os_error("QueryInformationJobObject(ExtendedLimit)"));
        }
        Ok(JobLimits {
            limit_flags: info.basic.limit_flags,
            active_process_limit: info.basic.active_process_limit,
            per_process_user_time_100ns: info.basic.per_process_user_time_limit,
            process_memory_limit: info.process_memory_limit,
        })
    }

    fn verify_job(process: Handle) -> io::Result<()> {
        let mut in_job: Bool = 0;
        if unsafe { IsProcessInJob(process, ptr::null_mut(), &mut in_job) } == 0 {
            return Err(os_error("IsProcessInJob"));
        }
        if in_job == 0 {
            return Err(io::Error::other(
                "child process is not assigned to a Job object",
            ));
        }
        policy::check_job_limits(&job_limits()?).map_err(io::Error::other)?;
        let mut ui: u32 = 0;
        if unsafe {
            QueryInformationJobObject(
                ptr::null_mut(),
                JOB_OBJECT_BASIC_UI_RESTRICTIONS,
                (&mut ui as *mut u32).cast(),
                size_of::<u32>() as u32,
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(os_error("QueryInformationJobObject(UIRestrictions)"));
        }
        policy::check_ui_limits(ui).map_err(io::Error::other)
    }

    fn mitigation(process: Handle, kind: i32, name: &str) -> io::Result<u32> {
        let mut flags: u32 = 0;
        if unsafe {
            GetProcessMitigationPolicy(
                process,
                kind,
                (&mut flags as *mut u32).cast(),
                size_of::<u32>(),
            )
        } == 0
        {
            return Err(os_error(name));
        }
        Ok(flags)
    }

    /// Reads a policy, turns it on when the step says so, and reads it back.
    fn enforce_mitigation(
        process: Handle,
        kind: i32,
        name: &str,
        step: impl Fn(u32) -> Result<MitigationStep, String>,
    ) -> io::Result<()> {
        let flags = mitigation(process, kind, name)?;
        let MitigationStep::Enable(bits) =
            step(flags).map_err(|e| io::Error::other(format!("{name}: {e}")))?
        else {
            return Ok(());
        };
        let wanted = flags | bits;
        if unsafe {
            SetProcessMitigationPolicy(kind, (&wanted as *const u32).cast(), size_of::<u32>())
        } == 0
        {
            return Err(os_error(name));
        }
        match step(mitigation(process, kind, name)?) {
            Ok(MitigationStep::Active) => Ok(()),
            Ok(MitigationStep::Enable(_)) => Err(io::Error::other(format!(
                "{name}: still inactive after enabling it"
            ))),
            Err(e) => Err(io::Error::other(format!("{name}: {e}"))),
        }
    }

    /// The mitigations the child may turn on itself; the parent sets them at creation already.
    /// Win32k system call disabling stays with the parent, which has an opt-out for security
    /// products that inject win32k-calling DLLs.
    pub(super) fn enforce_runtime_mitigations(process: Handle) -> io::Result<()> {
        enforce_mitigation(
            process,
            PROCESS_DYNAMIC_CODE_POLICY,
            "ProcessDynamicCodePolicy",
            policy::dynamic_code_step,
        )?;
        enforce_mitigation(
            process,
            PROCESS_STRICT_HANDLE_CHECK_POLICY,
            "ProcessStrictHandleCheckPolicy",
            |flags| Ok(policy::strict_handle_step(flags)),
        )?;
        enforce_mitigation(
            process,
            PROCESS_EXTENSION_POINT_DISABLE_POLICY,
            "ProcessExtensionPointDisablePolicy",
            |flags| Ok(policy::extension_point_step(flags)),
        )
    }

    fn verify_child_process_policy(process: Handle) -> io::Result<()> {
        let flags = mitigation(
            process,
            PROCESS_CHILD_PROCESS_POLICY,
            "ProcessChildProcessPolicy",
        )?;
        policy::check_child_process(flags)
            .map_err(|e| io::Error::other(format!("ProcessChildProcessPolicy: {e}")))
    }

    /// Every handle this process holds, with its attributes.
    fn handle_table(process: Handle) -> io::Result<Vec<HandleTableEntry>> {
        const HEADER: usize = 2 * size_of::<usize>();
        let mut bytes: usize = 64 * 1024;
        for _ in 0..8 {
            let mut buf = vec![0usize; bytes.div_ceil(size_of::<usize>())];
            let len = buf.len() * size_of::<usize>();
            let mut needed: u32 = 0;
            let status = unsafe {
                NtQueryInformationProcess(
                    process,
                    PROCESS_HANDLE_INFORMATION,
                    buf.as_mut_ptr().cast(),
                    u32::try_from(len).map_err(|_| io::Error::other("handle table too large"))?,
                    &mut needed,
                )
            };
            if status == STATUS_INFO_LENGTH_MISMATCH || status == STATUS_BUFFER_TOO_SMALL {
                bytes = (needed as usize).max(len * 2);
                continue;
            }
            if status < 0 {
                return Err(io::Error::other(format!(
                    "NtQueryInformationProcess(ProcessHandleInformation): NTSTATUS {status:#010x}"
                )));
            }
            let count = buf[0];
            let fits = count
                .checked_mul(size_of::<HandleTableEntry>())
                .and_then(|n| n.checked_add(HEADER))
                .is_some_and(|n| n <= len);
            if !fits {
                return Err(io::Error::other("handle table larger than its buffer"));
            }
            // SAFETY: the entries follow the two-word header and fit the buffer (checked);
            // the buffer is pointer-aligned.
            let entries = unsafe {
                std::slice::from_raw_parts(buf.as_ptr().add(2).cast::<HandleTableEntry>(), count)
            };
            return Ok(entries.to_vec());
        }
        Err(io::Error::other("handle table kept growing"))
    }

    /// The console connection and current directory handles in this process's parameters. The
    /// loader opens the current directory handle itself, and it may be inheritable; closing it
    /// would break relative paths, so it is kept (and made non-inheritable).
    ///
    /// PEB.ProcessParameters is at 4 pointers (winternl.h); in RTL_USER_PROCESS_PARAMETERS the
    /// ConsoleHandle follows four ULONGs (offset 16) and CurrentDirectory.Handle follows the
    /// console handle and flags, the three standard handles and CurrentDirectory.DosPath
    /// (offset 16 + 7 pointers: 0x48 on 64-bit, 0x2C on 32-bit Windows).
    fn parameter_handles(process: Handle) -> io::Result<[Handle; 2]> {
        const PTR: usize = size_of::<usize>();
        let mut basic = [0usize; 6];
        let status = unsafe {
            NtQueryInformationProcess(
                process,
                PROCESS_BASIC_INFORMATION,
                basic.as_mut_ptr().cast(),
                size_of::<[usize; 6]>() as u32,
                ptr::null_mut(),
            )
        };
        if status < 0 {
            return Err(io::Error::other(format!(
                "NtQueryInformationProcess(ProcessBasicInformation): NTSTATUS {status:#010x}"
            )));
        }
        let peb = basic[1] as *const u8;
        if peb.is_null() {
            return Err(io::Error::other("process environment block not found"));
        }
        // SAFETY: the PEB and its process parameters live for the whole process.
        let params = unsafe { peb.add(4 * PTR).cast::<*const u8>().read_unaligned() };
        if params.is_null() {
            return Err(io::Error::other("process parameters not found"));
        }
        Ok(unsafe {
            [
                params.add(16).cast::<Handle>().read_unaligned(),
                params.add(16 + 7 * PTR).cast::<Handle>().read_unaligned(),
            ]
        })
    }

    /// Closes every inheritable handle except stdin, stdout, stderr and the parameter handles
    /// above, makes those non-inheritable, and fails unless no inheritable handle is left. The
    /// parent passes only the three stdio handles (PROC_THREAD_ATTRIBUTE_HANDLE_LIST); this is
    /// the child's own check, the Windows counterpart of close_range on Linux.
    pub(super) fn close_inherited_handles(process: Handle) -> io::Result<()> {
        let mut keep: Vec<Handle> = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
            .into_iter()
            .map(|which| unsafe { GetStdHandle(which) })
            .collect();
        keep.extend(parameter_handles(process)?);
        keep.retain(|&h| !h.is_null() && h != INVALID_HANDLE_VALUE);
        for entry in handle_table(process)? {
            if entry.handle_attributes & OBJ_INHERIT != 0
                && !keep.contains(&entry.handle_value)
                && unsafe { CloseHandle(entry.handle_value) } == 0
            {
                return Err(os_error("CloseHandle"));
            }
        }
        for entry in handle_table(process)? {
            if entry.handle_attributes & OBJ_INHERIT != 0
                && unsafe { SetHandleInformation(entry.handle_value, HANDLE_FLAG_INHERIT, 0) } == 0
            {
                return Err(os_error("SetHandleInformation"));
            }
        }
        let left = handle_table(process)?
            .iter()
            .filter(|entry| entry.handle_attributes & OBJ_INHERIT != 0)
            .count();
        if left != 0 {
            return Err(io::Error::other(format!(
                "{left} inheritable handles remain"
            )));
        }
        Ok(())
    }

    fn harden_delayed_mitigations(process: Handle) {
        // Best-effort delayed mitigations; preserve any flags already set at process creation.
        let mut image_load: u32 = 0;
        let _ = unsafe {
            GetProcessMitigationPolicy(
                process,
                PROCESS_IMAGE_LOAD_POLICY,
                (&mut image_load as *mut u32).cast(),
                size_of::<u32>(),
            )
        };
        image_load |= PREFER_SYSTEM32_IMAGES;
        let _ = unsafe {
            SetProcessMitigationPolicy(
                PROCESS_IMAGE_LOAD_POLICY,
                (&image_load as *const u32).cast(),
                size_of::<u32>(),
            )
        };

        let mut signature: u32 = 0;
        let _ = unsafe {
            GetProcessMitigationPolicy(
                process,
                PROCESS_SIGNATURE_POLICY,
                (&mut signature as *mut u32).cast(),
                size_of::<u32>(),
            )
        };
        signature |= MICROSOFT_SIGNED_ONLY;
        let _ = unsafe {
            SetProcessMitigationPolicy(
                PROCESS_SIGNATURE_POLICY,
                (&signature as *const u32).cast(),
                size_of::<u32>(),
            )
        };
    }

    pub(super) fn apply() -> io::Result<()> {
        // Each error names its step first: the protocol's fatal frame keeps the text before ':'.
        let step = |name, error| io::Error::other(format!("{name}: {error}"));
        let process = unsafe { GetCurrentProcess() };
        verify_token(process)?;
        clear_environment().map_err(|e| step("clear environment", e))?;
        verify_job(process).map_err(|e| step("job", e))?;
        verify_child_process_policy(process)?;
        enforce_runtime_mitigations(process)?;
        close_inherited_handles(process).map_err(|e| step("close handles", e))?;
        harden_delayed_mitigations(process);
        Ok(())
    }

    /// The steps that do not need the host's AppContainer, for this crate's Windows tests.
    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) mod testing {
        use super::*;

        pub fn clear_environment() -> io::Result<()> {
            super::clear_environment()
        }

        pub fn close_inherited_handles() -> io::Result<()> {
            super::close_inherited_handles(unsafe { GetCurrentProcess() })
        }

        pub fn enforce_runtime_mitigations() -> io::Result<()> {
            super::enforce_runtime_mitigations(unsafe { GetCurrentProcess() })
        }

        pub fn verify_job() -> io::Result<()> {
            super::verify_job(unsafe { GetCurrentProcess() })
        }

        pub fn job_limits() -> io::Result<JobLimits> {
            super::job_limits()
        }

        pub fn mitigation_flags(kind: i32) -> io::Result<u32> {
            super::mitigation(unsafe { GetCurrentProcess() }, kind, "mitigation")
        }

        pub const DYNAMIC_CODE_POLICY: i32 = PROCESS_DYNAMIC_CODE_POLICY;
        pub const STRICT_HANDLE_CHECK_POLICY: i32 = PROCESS_STRICT_HANDLE_CHECK_POLICY;

        /// True while the handle value names an open handle.
        pub fn handle_is_open(handle: usize) -> bool {
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn GetHandleInformation(h_object: Handle, flags: *mut u32) -> Bool;
            }
            let mut flags = 0u32;
            unsafe { GetHandleInformation(handle as Handle, &mut flags) != 0 }
        }

        /// Marks a handle inheritable, so a child started next receives it.
        pub fn make_inheritable(handle: usize) -> io::Result<()> {
            if unsafe {
                SetHandleInformation(handle as Handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT)
            } == 0
            {
                return Err(os_error("SetHandleInformation"));
            }
            Ok(())
        }

        /// Puts this process in a new job carrying the host's extended limits (no UI limits: a
        /// nested job may not have them). The job handle is leaked on purpose: the job must
        /// outlive the test.
        pub fn confine_to_new_job() -> io::Result<()> {
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> Handle;
                fn SetInformationJobObject(
                    job: Handle,
                    info_class: i32,
                    info: *const c_void,
                    info_length: u32,
                ) -> Bool;
                fn AssignProcessToJobObject(job: Handle, process: Handle) -> Bool;
            }
            let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
            if job.is_null() {
                return Err(os_error("CreateJobObjectW"));
            }
            let required = JobLimits::required();
            // SAFETY: plain-data struct.
            let mut info: JobExtendedLimitInformation = unsafe { std::mem::zeroed() };
            info.basic.limit_flags = required.limit_flags;
            info.basic.active_process_limit = required.active_process_limit;
            info.basic.per_process_user_time_limit = required.per_process_user_time_100ns;
            info.process_memory_limit = required.process_memory_limit;
            if unsafe {
                SetInformationJobObject(
                    job,
                    JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                    (&info as *const JobExtendedLimitInformation).cast(),
                    size_of::<JobExtendedLimitInformation>() as u32,
                )
            } == 0
            {
                return Err(os_error("SetInformationJobObject"));
            }
            if unsafe { AssignProcessToJobObject(job, GetCurrentProcess()) } == 0 {
                return Err(os_error("AssignProcessToJobObject"));
            }
            Ok(())
        }
    }
}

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
        // Extra flags (the host also sets KILL_ON_JOB_CLOSE, 0x2000) are fine.
        stricter.limit_flags |= 0x2000;
        assert_eq!(policy::check_job_limits(&stricter), Ok(()));
    }

    #[test]
    fn windows_job_policy_refuses_each_missing_or_looser_limit() {
        let base = JobLimits::required();
        let cases: [(&str, JobLimits); 11] = [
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
