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

#[cfg(target_os = "windows")]
mod platform {
    use std::{ffi::c_void, io, mem::size_of, ptr};

    type Handle = *mut c_void;
    type Bool = i32;

    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_IS_APP_CONTAINER: i32 = 29;
    const TOKEN_CAPABILITIES: i32 = 30;

    const PROCESS_DYNAMIC_CODE_POLICY: i32 = 2;
    const PROCESS_SIGNATURE_POLICY: i32 = 8;
    const PROCESS_IMAGE_LOAD_POLICY: i32 = 10;
    const PROCESS_CHILD_PROCESS_POLICY: i32 = 13;

    const PROHIBIT_DYNAMIC_CODE: u32 = 1 << 0;
    const NO_CHILD_PROCESS_CREATION: u32 = 1 << 0;
    const PREFER_SYSTEM32_IMAGES: u32 = 1 << 2;
    const MICROSOFT_SIGNED_ONLY: u32 = 1 << 0;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> Handle;
        fn CloseHandle(h_object: Handle) -> Bool;
        fn IsProcessInJob(process_handle: Handle, job_handle: Handle, result: *mut Bool) -> Bool;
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

    fn verify_environment() -> io::Result<()> {
        let mut keys = Vec::new();
        for (key, _) in std::env::vars_os() {
            let Some(name) = key.to_str() else {
                return Err(io::Error::other(
                    "environment: unexpected non-UTF-8 environment variable",
                ));
            };
            keys.push(name.to_owned());
        }
        super::validate_windows_env_keys(keys.iter().map(String::as_str))
            .map_err(|err| io::Error::other(format!("environment: {err}")))
    }

    fn verify_token(process: Handle) -> io::Result<()> {
        let mut raw_token: Handle = ptr::null_mut();
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut raw_token) } == 0
            || raw_token.is_null()
        {
            return Err(io::Error::other(format!(
                "OpenProcessToken: {}",
                io::Error::last_os_error()
            )));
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
            return Err(io::Error::other(format!(
                "TokenIsAppContainer: {}",
                io::Error::last_os_error()
            )));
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
            return Err(io::Error::other(format!(
                "TokenCapabilities: {}",
                io::Error::last_os_error()
            )));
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
            return Err(io::Error::other(format!(
                "TokenCapabilities: {}",
                io::Error::last_os_error()
            )));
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

    fn verify_job(process: Handle) -> io::Result<()> {
        let mut in_job: Bool = 0;
        if unsafe { IsProcessInJob(process, ptr::null_mut(), &mut in_job) } == 0 {
            return Err(io::Error::other(format!(
                "IsProcessInJob: {}",
                io::Error::last_os_error()
            )));
        }
        if in_job == 0 {
            return Err(io::Error::other(
                "IsProcessInJob: child process is not assigned to a Job object",
            ));
        }
        Ok(())
    }

    fn verify_mitigations(process: Handle) -> io::Result<()> {
        let mut dynamic_code: u32 = 0;
        if unsafe {
            GetProcessMitigationPolicy(
                process,
                PROCESS_DYNAMIC_CODE_POLICY,
                (&mut dynamic_code as *mut u32).cast(),
                size_of::<u32>(),
            )
        } == 0
        {
            return Err(io::Error::other(format!(
                "ProcessDynamicCodePolicy: {}",
                io::Error::last_os_error()
            )));
        }
        if (dynamic_code & PROHIBIT_DYNAMIC_CODE) == 0 {
            return Err(io::Error::other(
                "ProcessDynamicCodePolicy: dynamic code prohibition is not active",
            ));
        }

        let mut child_process: u32 = 0;
        if unsafe {
            GetProcessMitigationPolicy(
                process,
                PROCESS_CHILD_PROCESS_POLICY,
                (&mut child_process as *mut u32).cast(),
                size_of::<u32>(),
            )
        } == 0
        {
            return Err(io::Error::other(format!(
                "ProcessChildProcessPolicy: {}",
                io::Error::last_os_error()
            )));
        }
        if (child_process & NO_CHILD_PROCESS_CREATION) == 0 {
            return Err(io::Error::other(
                "ProcessChildProcessPolicy: child process restriction is not active",
            ));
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
        let process = unsafe { GetCurrentProcess() };
        verify_environment()?;
        verify_token(process)?;
        verify_job(process)?;
        verify_mitigations(process)?;
        harden_delayed_mitigations(process);
        Ok(())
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
    use super::{macos_seatbelt_profile, validate_windows_env_keys};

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
