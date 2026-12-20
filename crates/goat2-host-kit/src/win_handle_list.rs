//! Explicit Windows child-process handle inheritance hygiene (`STARTUPINFOEXW` +
//! `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`) and cross-platform isolated stdio spawning.
//!
//! On Windows, `CreateProcessW(..., bInheritHandles = TRUE, ...)` inherits every inheritable handle
//! open in the host process (sockets, SQLite file descriptors, or pipe handles transiently marked
//! inheritable by another library or thread) unless `EXTENDED_STARTUPINFO_PRESENT` is paired with a
//! `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` attribute. This module provides:
//! - Pure, cross-platform tested builders for Windows command-line quoting, sorted Unicode
//!   environment blocks, handle-list sanitization/deduplication, and creation flags.
//! - A `#[cfg(windows)]` RAII `STARTUPINFOEXW` + `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` spawner that
//!   runs under [`goat2_engine_api::spawn_guard::spawn_locked`], marks only the child's explicit
//!   stdin/stdout/stderr handles inheritable during the locked spawn window, and releases all
//!   child-side handles before exiting the lock.
//! - A cross-platform [`spawn_isolated_stdio_child`] entry point wired into
//!   [`crate::process_bg`] so shared host process helpers inherit strictly their explicit stdio.

use std::collections::HashSet;
use std::io;
use std::path::PathBuf;

/// Windows `CREATE_NO_WINDOW` creation flag (`0x0800_0000`).
pub const WIN_CREATE_NO_WINDOW: u32 = goat2_engine_api::spawn_guard::CREATE_NO_WINDOW;
/// Windows `EXTENDED_STARTUPINFO_PRESENT` creation flag (`0x0008_0000`).
pub const WIN_EXTENDED_STARTUPINFO_PRESENT: u32 = 0x0008_0000;
/// Windows `CREATE_UNICODE_ENVIRONMENT` creation flag (`0x0000_0400`).
pub const WIN_CREATE_UNICODE_ENVIRONMENT: u32 = 0x0000_0400;

/// How one stdio stream is wired for a spawned child process.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum StdioMode {
    /// Redirect to the OS null device (`\\.\NUL` on Windows, `/dev/null` on Unix).
    #[default]
    Null,
    /// Create a fresh non-inheritable pipe and expose the parent end on the returned child.
    Piped,
}

/// Specification for spawning a host child process with strictly bounded handle inheritance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExplicitHandleSpawnSpec {
    /// Executable name or path.
    pub program: String,
    /// Positional arguments passed to `program`.
    pub args: Vec<String>,
    /// Optional working directory for the child.
    pub cwd: Option<PathBuf>,
    /// Optional explicit environment overrides merged on top of the scrubbed host environment
    /// (or used verbatim when `scrub_host_runtime_env` is `false` and `clear_env` is `true`).
    pub env_overrides: Vec<(String, String)>,
    /// When `true`, start from an empty environment plus `env_overrides` instead of inheriting the
    /// scrubbed host environment.
    pub clear_env: bool,
    /// When `true` (default), strip GOAT host runtime and credential environment variables via
    /// [`crate::process_bg::should_scrub_env_key`] and
    /// [`goat2_engine_api::process::is_host_runtime_env_key`].
    pub scrub_host_runtime_env: bool,
    pub stdin: StdioMode,
    pub stdout: StdioMode,
    pub stderr: StdioMode,
    /// Additional Windows `CreateProcessW` creation flags (e.g. `CREATE_SUSPENDED`).
    /// [`WIN_CREATE_NO_WINDOW`] is always enforced automatically.
    pub extra_creation_flags: u32,
}

impl ExplicitHandleSpawnSpec {
    /// Creates a new specification with null stdio, host-runtime env scrubbing enabled, and
    /// `CREATE_NO_WINDOW` enforced.
    pub fn new(program: impl Into<String>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            cwd: None,
            env_overrides: Vec::new(),
            clear_env: false,
            scrub_host_runtime_env: true,
            stdin: StdioMode::Null,
            stdout: StdioMode::Null,
            stderr: StdioMode::Null,
            extra_creation_flags: 0,
        }
    }

    pub fn arg(mut self, arg: impl Into<String>) -> Self {
        self.args.push(arg.into());
        self
    }

    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    pub fn cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    pub fn env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env_overrides.push((key.into(), value.into()));
        self
    }

    pub fn stdin(mut self, mode: StdioMode) -> Self {
        self.stdin = mode;
        self
    }

    pub fn stdout(mut self, mode: StdioMode) -> Self {
        self.stdout = mode;
        self
    }

    pub fn stderr(mut self, mode: StdioMode) -> Self {
        self.stderr = mode;
        self
    }
}

/// Sanitizes and deduplicates raw handle values destined for `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`.
///
/// Win32 rejects null handles (`0`), `INVALID_HANDLE_VALUE` (`-1isize`), pseudo-handles
/// (`GetCurrentProcess()` = `-1isize`, `GetCurrentThread()` = `-2isize`), and duplicate entries
/// with `ERROR_INVALID_PARAMETER`. Order of first occurrence is preserved.
pub fn sanitize_handle_list(handles: &[usize]) -> Vec<usize> {
    const INVALID_OR_CURRENT_PROCESS: usize = (-1isize) as usize;
    const CURRENT_THREAD_PSEUDO: usize = (-2isize) as usize;

    let mut seen = HashSet::with_capacity(handles.len());
    let mut out = Vec::with_capacity(handles.len());
    for &handle in handles {
        if handle == 0 || handle == INVALID_OR_CURRENT_PROCESS || handle == CURRENT_THREAD_PSEUDO {
            continue;
        }
        if seen.insert(handle) {
            out.push(handle);
        }
    }
    out
}

/// Windows `DETACHED_PROCESS` creation flag (`0x0000_0008`), mutually exclusive with `CREATE_NO_WINDOW`.
const WIN_DETACHED_PROCESS: u32 = 0x0000_0008;
/// Windows `CREATE_NEW_CONSOLE` creation flag (`0x0000_0010`), mutually exclusive with `CREATE_NO_WINDOW`.
const WIN_CREATE_NEW_CONSOLE: u32 = 0x0000_0010;

/// Computes the exact Windows `CreateProcessW` `dwCreationFlags`.
///
/// - Always sets [`WIN_CREATE_NO_WINDOW`] and strips mutually exclusive `DETACHED_PROCESS` /
///   `CREATE_NEW_CONSOLE` flags so `CreateProcessW` never fails with `ERROR_INVALID_PARAMETER`.
/// - Sets [`WIN_EXTENDED_STARTUPINFO_PRESENT`] if and only if a non-empty
///   `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` attribute list is attached.
/// - Sets [`WIN_CREATE_UNICODE_ENVIRONMENT`] if and only if a UTF-16 environment block is passed.
pub fn prepare_creation_flags(extra_flags: u32, has_handle_list: bool, has_env_block: bool) -> u32 {
    let sanitized_extra = extra_flags
        & !(WIN_EXTENDED_STARTUPINFO_PRESENT | WIN_DETACHED_PROCESS | WIN_CREATE_NEW_CONSOLE);
    let mut flags = sanitized_extra | WIN_CREATE_NO_WINDOW;
    if has_handle_list {
        flags |= WIN_EXTENDED_STARTUPINFO_PRESENT;
    }
    if has_env_block {
        flags |= WIN_CREATE_UNICODE_ENVIRONMENT;
    }
    flags
}

/// Returns `true` when `program` resolves to a Windows `.bat` or `.cmd` batch script after
/// stripping trailing ASCII spaces and dots (Windows filename normalization). Passing batch
/// scripts through `CreateProcessW` with MSVC-CRT quoting implicitly invokes `cmd.exe /c` and is
/// vulnerable to command-metacharacter injection (CVE-2024-24576).
pub fn is_windows_batch_program(program: &str) -> bool {
    let leaf = program.rsplit(['\\', '/']).next().unwrap_or(program);
    let normalized = leaf.trim_end_matches([' ', '.']);
    normalized
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("bat") || ext.eq_ignore_ascii_case("cmd"))
}

/// Quotes one Windows argument according to MSVC CRT / `CommandLineToArgvW` rules.
fn quote_windows_arg(arg: &str, out: &mut String) {
    let needs_quotes = arg.is_empty()
        || arg
            .chars()
            .any(|c| c == ' ' || c == '\t' || c == '"' || c == '\n' || c == '\x0b');
    if !needs_quotes {
        out.push_str(arg);
        return;
    }
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                for _ in 0..(backslashes * 2 + 1) {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            }
            _ => {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                out.push(ch);
                backslashes = 0;
            }
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
}

/// Encodes `(program, args)` into a NUL-terminated UTF-16 command line for `CreateProcessW`.
///
/// Rejects empty `program`, embedded NUL characters in `program` or any argument, and Windows
/// `.bat`/`.cmd` batch scripts (which would implicitly invoke `cmd.exe /c` under `CreateProcessW`).
pub fn encode_windows_command_line(program: &str, args: &[String]) -> io::Result<Vec<u16>> {
    if program.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "program path must not be empty",
        ));
    }
    if program.contains('\0') || args.iter().any(|a| a.contains('\0')) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "command line argument contains embedded NUL byte",
        ));
    }
    if is_windows_batch_program(program) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "refusing direct CreateProcessW launch of Windows .bat/.cmd batch script",
        ));
    }
    let mut cmdline = String::new();
    quote_windows_arg(program, &mut cmdline);
    for arg in args {
        cmdline.push(' ');
        quote_windows_arg(arg, &mut cmdline);
    }
    let mut wide: Vec<u16> = cmdline.encode_utf16().collect();
    wide.push(0);
    Ok(wide)
}

/// Validates and encodes a Windows Unicode environment block (`KEY=VALUE\0...\0\0`) sorted
/// case-insensitively by UTF-16 code unit (required by Win32 `CREATE_UNICODE_ENVIRONMENT`).
///
/// - Rejects empty keys, NUL characters in keys or values, and `=` anywhere after byte index 0
///   (allowing Windows' hidden per-drive working-directory entries such as `=C:`).
/// - Deduplicates keys case-insensitively (last entry wins).
/// - Encodes an empty environment as `[0, 0]`.
pub fn encode_windows_env_block(env: &[(String, String)]) -> io::Result<Vec<u16>> {
    let mut deduped: Vec<(String, String, Vec<u16>)> = Vec::with_capacity(env.len());
    for (key, value) in env {
        if key.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "environment variable key must not be empty",
            ));
        }
        if key.contains('\0') || value.contains('\0') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "environment variable contains embedded NUL byte",
            ));
        }
        // Windows permits hidden drive-cwd keys starting with '=' (e.g. "=C:"), never '=' later.
        if key.strip_prefix('=').unwrap_or(key).contains('=') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "environment variable key contains '='",
            ));
        }
        let fold_key: Vec<u16> = key.to_uppercase().encode_utf16().collect();
        if let Some(existing) = deduped.iter_mut().find(|(_, _, fk)| *fk == fold_key) {
            existing.0 = key.clone();
            existing.1 = value.clone();
        } else {
            deduped.push((key.clone(), value.clone(), fold_key));
        }
    }
    if deduped.is_empty() {
        return Ok(vec![0, 0]);
    }
    deduped.sort_by(|a, b| a.2.cmp(&b.2));

    let mut block = Vec::new();
    for (key, value, _) in deduped {
        block.extend(key.encode_utf16());
        block.push(b'=' as u16);
        block.extend(value.encode_utf16());
        block.push(0);
    }
    block.push(0);
    Ok(block)
}

/// Builds the child environment from `base_env` (scrubbing GOAT host runtime/credential keys when
/// `scrub` is `true` and filtering hidden `=`-prefixed Windows drive-cwd keys) plus `overrides`.
pub fn build_child_env<I>(
    base_env: I,
    scrub: bool,
    overrides: &[(String, String)],
) -> Vec<(String, String)>
where
    I: IntoIterator<Item = (String, String)>,
{
    let mut out = Vec::new();
    for (key, value) in base_env {
        if key.is_empty() || key.starts_with('=') {
            continue;
        }
        if scrub
            && (crate::process_bg::should_scrub_env_key(&key)
                || goat2_engine_api::process::is_host_runtime_env_key(&key))
        {
            continue;
        }
        out.push((key, value));
    }
    for (key, value) in overrides {
        out.push((key.clone(), value.clone()));
    }
    out
}

/// Collects the current process environment with host-runtime/credential keys scrubbed (unless
/// `spec.clear_env` is set) and merges `spec.env_overrides`.
pub fn resolve_spec_env(spec: &ExplicitHandleSpawnSpec) -> Vec<(String, String)> {
    if spec.clear_env {
        return spec.env_overrides.clone();
    }
    let current = std::env::vars_os().filter_map(|(k, v)| {
        let key = k.into_string().ok()?;
        let val = v.into_string().ok()?;
        Some((key, val))
    });
    build_child_env(current, spec.scrub_host_runtime_env, &spec.env_overrides)
}

#[cfg(windows)]
mod platform_windows {
    use std::fs::File;
    use std::io;
    use std::os::windows::ffi::OsStrExt as _;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::ptr;

    use windows_sys::Win32::Foundation::{
        ERROR_INSUFFICIENT_BUFFER, GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE,
        HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation,
    };
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::Pipes::CreatePipe;
    use windows_sys::Win32::System::Threading::{
        CREATE_SUSPENDED, CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
        InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
        PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES,
        STARTUPINFOEXW, STARTUPINFOW, TerminateProcess, UpdateProcThreadAttribute,
        WaitForSingleObject,
    };

    use super::{
        ExplicitHandleSpawnSpec, StdioMode, encode_windows_command_line, encode_windows_env_block,
        prepare_creation_flags, resolve_spec_env, sanitize_handle_list,
    };

    const INFINITE: u32 = 0xFFFF_FFFF;
    const WAIT_OBJECT_0: u32 = 0;

    /// RAII wrapper for a Win32 `PROC_THREAD_ATTRIBUTE_LIST` containing
    /// `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`.
    ///
    /// Keeps both the pointer-aligned attribute list storage and the pinned `HANDLE` array alive
    /// at stable addresses until `DeleteProcThreadAttributeList` executes in `Drop`.
    pub struct ProcThreadAttributeList {
        storage: Box<[usize]>,
        _pinned_handles: Box<[HANDLE]>,
    }

    impl ProcThreadAttributeList {
        /// Initializes a single-attribute `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` for `handles`.
        ///
        /// Caller must ensure `handles` is non-empty, deduplicated, valid, and marked
        /// `HANDLE_FLAG_INHERIT`.
        pub fn new_handle_list(handles: Vec<HANDLE>) -> io::Result<Self> {
            if handles.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "PROC_THREAD_ATTRIBUTE_HANDLE_LIST requires at least one handle",
                ));
            }
            let mut size = 0usize;
            // SAFETY: querying required attribute-list byte size with null pointer.
            unsafe {
                InitializeProcThreadAttributeList(ptr::null_mut(), 1, 0, &mut size);
            }
            let last_err = unsafe { GetLastError() };
            if size == 0 || last_err != ERROR_INSUFFICIENT_BUFFER {
                return Err(io::Error::from_raw_os_error(last_err as i32));
            }
            let word_count = size.div_ceil(std::mem::size_of::<usize>());
            let mut storage = vec![0usize; word_count].into_boxed_slice();
            let list_ptr = storage.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
            // SAFETY: storage is pointer-aligned and at least `size` bytes.
            let ok = unsafe { InitializeProcThreadAttributeList(list_ptr, 1, 0, &mut size) };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }

            let pinned_handles = handles.into_boxed_slice();
            let mut guard = Self {
                storage,
                _pinned_handles: pinned_handles,
            };
            let handles_ptr = guard._pinned_handles.as_ptr().cast();
            let handles_bytes = std::mem::size_of_val(&*guard._pinned_handles);
            // SAFETY: `guard.storage` is initialized and uniquely borrowed via `as_mut_ptr()`;
            // `guard._pinned_handles` is heap-pinned and outlives `guard` (cannot move before
            // `DeleteProcThreadAttributeList` runs in Drop).
            let ok = unsafe {
                UpdateProcThreadAttribute(
                    guard.storage.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST,
                    0,
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                    handles_ptr,
                    handles_bytes,
                    ptr::null_mut(),
                    ptr::null(),
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(guard)
        }

        pub fn as_mut_ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
            self.storage.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST
        }
    }

    impl Drop for ProcThreadAttributeList {
        fn drop(&mut self) {
            // SAFETY: initialized in `new_handle_list`; `_pinned_handles` drops after this body.
            unsafe {
                DeleteProcThreadAttributeList(self.as_mut_ptr());
            }
        }
    }

    /// RAII guard clearing `HANDLE_FLAG_INHERIT` on all temporarily inheritable handles before
    /// leaving [`goat2_engine_api::spawn_guard::spawn_locked`].
    struct InheritFlagGuard {
        handles: Vec<HANDLE>,
    }

    impl InheritFlagGuard {
        fn mark_inheritable(handles: &[HANDLE]) -> io::Result<Self> {
            let mut marked = Vec::with_capacity(handles.len());
            for &h in handles {
                // SAFETY: `h` is a live kernel handle owned by the caller for this spawn window.
                let ok =
                    unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) };
                if ok == 0 {
                    let err = io::Error::last_os_error();
                    // Best-effort rollback of handles already marked before returning error.
                    for prev in marked {
                        unsafe {
                            SetHandleInformation(prev, HANDLE_FLAG_INHERIT, 0);
                        }
                    }
                    return Err(err);
                }
                marked.push(h);
            }
            Ok(Self { handles: marked })
        }
    }

    impl Drop for InheritFlagGuard {
        fn drop(&mut self) {
            for &h in &self.handles {
                // SAFETY: handles remain open until after this guard drops inside `spawn_locked`.
                unsafe {
                    SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0);
                }
            }
        }
    }

    fn make_non_inheritable_pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: ptr::null_mut(),
            bInheritHandle: 0,
        };
        let mut read_end: HANDLE = ptr::null_mut();
        let mut write_end: HANDLE = ptr::null_mut();
        // SAFETY: valid pointers; both ends start non-inheritable (`bInheritHandle = 0`).
        let ok = unsafe { CreatePipe(&mut read_end, &mut write_end, &sa, 0) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: CreatePipe succeeded and returned two freshly owned handles.
        let read = unsafe { OwnedHandle::from_raw_handle(read_end) };
        let write = unsafe { OwnedHandle::from_raw_handle(write_end) };
        Ok((read, write))
    }

    fn open_nul_handle(write: bool) -> io::Result<OwnedHandle> {
        let path: Vec<u16> = r"\\.\NUL".encode_utf16().chain(Some(0)).collect();
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: ptr::null_mut(),
            bInheritHandle: 0,
        };
        let access = if write { GENERIC_WRITE } else { GENERIC_READ };
        // SAFETY: NUL-terminated wide path, valid `SECURITY_ATTRIBUTES` with `bInheritHandle = 0`,
        // shared read/write access required by `\\.\NUL`.
        let raw = unsafe {
            CreateFileW(
                path.as_ptr(),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                &sa,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                ptr::null_mut(),
            )
        };
        if raw.is_null() || raw == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `CreateFileW` returned a fresh valid handle.
        Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
    }

    /// A Windows child process spawned with explicit `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` isolation.
    pub struct ExplicitHandleChild {
        pid: u32,
        process: OwnedHandle,
        suspended_thread: Option<OwnedHandle>,
        pub stdin: Option<File>,
        pub stdout: Option<File>,
        pub stderr: Option<File>,
    }

    impl ExplicitHandleChild {
        pub fn pid(&self) -> u32 {
            self.pid
        }

        pub fn process_handle(&self) -> &OwnedHandle {
            &self.process
        }

        /// Resumes the primary thread if the child was spawned with `CREATE_SUSPENDED`.
        pub fn resume_if_suspended(&mut self) -> io::Result<()> {
            if let Some(thread) = self.suspended_thread.take() {
                // SAFETY: valid owned primary thread handle from `CreateProcessW`.
                let prev = unsafe { ResumeThread(thread.as_raw_handle()) };
                if prev == u32::MAX {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        }

        /// Waits for the child process to exit and returns its raw Windows exit code.
        pub fn wait_exit_code(&self) -> io::Result<u32> {
            // SAFETY: valid owned process handle.
            let wait = unsafe { WaitForSingleObject(self.process.as_raw_handle(), INFINITE) };
            if wait != WAIT_OBJECT_0 {
                return Err(io::Error::last_os_error());
            }
            let mut code = 0u32;
            // SAFETY: valid owned process handle and writable `code`.
            if unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &mut code) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(code)
        }

        /// Terminates the child process immediately.
        pub fn kill(&self) -> io::Result<()> {
            // SAFETY: valid owned process handle.
            if unsafe { TerminateProcess(self.process.as_raw_handle(), 1) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
    }

    /// Spawns a Windows child process whose inherited handles are strictly restricted via
    /// `STARTUPINFOEXW` + `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` to its explicit stdin/stdout/stderr.
    pub fn spawn_with_explicit_handles(
        spec: &ExplicitHandleSpawnSpec,
    ) -> io::Result<ExplicitHandleChild> {
        let mut cmdline = encode_windows_command_line(&spec.program, &spec.args)?;
        let cwd_wide: Option<Vec<u16>> = match &spec.cwd {
            Some(path) => {
                let text = path.as_os_str();
                if text.encode_wide().any(|u| u == 0) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "cwd contains embedded NUL byte",
                    ));
                }
                Some(text.encode_wide().chain(Some(0)).collect())
            }
            None => None,
        };
        let env_pairs = resolve_spec_env(spec);
        let env_block = encode_windows_env_block(&env_pairs)?;

        let (child_stdin, parent_stdin): (OwnedHandle, Option<File>) = match spec.stdin {
            StdioMode::Null => (open_nul_handle(false)?, None),
            StdioMode::Piped => {
                let (read, write) = make_non_inheritable_pipe()?;
                (read, Some(File::from(write)))
            }
        };
        let (child_stdout, parent_stdout): (OwnedHandle, Option<File>) = match spec.stdout {
            StdioMode::Null => (open_nul_handle(true)?, None),
            StdioMode::Piped => {
                let (read, write) = make_non_inheritable_pipe()?;
                (write, Some(File::from(read)))
            }
        };
        let (child_stderr, parent_stderr): (OwnedHandle, Option<File>) = match spec.stderr {
            StdioMode::Null => (open_nul_handle(true)?, None),
            StdioMode::Piped => {
                let (read, write) = make_non_inheritable_pipe()?;
                (write, Some(File::from(read)))
            }
        };

        let raw_list = sanitize_handle_list(&[
            child_stdin.as_raw_handle() as usize,
            child_stdout.as_raw_handle() as usize,
            child_stderr.as_raw_handle() as usize,
        ]);
        let handle_list: Vec<HANDLE> = raw_list.into_iter().map(|h| h as HANDLE).collect();
        let has_handles = !handle_list.is_empty();
        let creation_flags = prepare_creation_flags(spec.extra_creation_flags, has_handles, true);

        // Serialize `HANDLE_FLAG_INHERIT` + `CreateProcessW` under the host-wide spawn lock and
        // drop all child-side handles + inherit flags before exiting the lock.
        let (pid, process, thread) = goat2_engine_api::spawn_guard::spawn_locked(|| {
            let _inherit_guard = InheritFlagGuard::mark_inheritable(&handle_list)?;
            let mut attr_list = if has_handles {
                Some(ProcThreadAttributeList::new_handle_list(handle_list)?)
            } else {
                None
            };

            // SAFETY: plain Win32 POD structs zero-initialized before setting `cb`.
            let mut si: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
            if let Some(ref mut attrs) = attr_list {
                si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
                si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
                si.StartupInfo.hStdInput = child_stdin.as_raw_handle();
                si.StartupInfo.hStdOutput = child_stdout.as_raw_handle();
                si.StartupInfo.hStdError = child_stderr.as_raw_handle();
                si.lpAttributeList = attrs.as_mut_ptr();
            } else {
                si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
                si.StartupInfo.dwFlags = 0;
                si.lpAttributeList = ptr::null_mut();
            }

            // SAFETY: plain Win32 POD output struct.
            let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
            let cwd_ptr = cwd_wide.as_ref().map_or(ptr::null(), Vec::as_ptr);
            let inherit_flag = if has_handles { 1 } else { 0 };

            // SAFETY: all pointers (`cmdline`, `env_block`, `cwd_ptr`, `si`, `pi`) are valid and
            // pinned for the entire `CreateProcessW` call; `si.StartupInfo.cb` matches the active
            // `EXTENDED_STARTUPINFO_PRESENT` flag.
            let ok = unsafe {
                CreateProcessW(
                    ptr::null(),
                    cmdline.as_mut_ptr(),
                    ptr::null(),
                    ptr::null(),
                    inherit_flag,
                    creation_flags,
                    env_block.as_ptr().cast(),
                    cwd_ptr,
                    &si.StartupInfo,
                    &mut pi,
                )
            };

            let last_err = (ok == 0).then(io::Error::last_os_error);

            // Drop inherit guard and child-side ends BEFORE releasing `spawn_locked`.
            drop(attr_list);
            drop(_inherit_guard);
            drop(child_stdin);
            drop(child_stdout);
            drop(child_stderr);

            if let Some(err) = last_err {
                return Err(err);
            }
            // SAFETY: `CreateProcessW` succeeded and returned freshly owned process & thread handles.
            let process = unsafe { OwnedHandle::from_raw_handle(pi.hProcess) };
            let thread = unsafe { OwnedHandle::from_raw_handle(pi.hThread) };
            Ok((pi.dwProcessId, process, thread))
        })?;

        let suspended_thread = if (creation_flags & CREATE_SUSPENDED) != 0 {
            Some(thread)
        } else {
            drop(thread);
            None
        };

        Ok(ExplicitHandleChild {
            pid,
            process,
            suspended_thread,
            stdin: parent_stdin,
            stdout: parent_stdout,
            stderr: parent_stderr,
        })
    }
}

#[cfg(windows)]
pub use platform_windows::{
    ExplicitHandleChild, ProcThreadAttributeList, spawn_with_explicit_handles,
};

/// Cross-platform child handle returned by [`spawn_isolated_stdio_child`].
pub struct IsolatedStdioChild {
    #[cfg(windows)]
    inner: ExplicitHandleChild,
    #[cfg(not(windows))]
    inner: std::process::Child,
}

impl IsolatedStdioChild {
    /// OS process identifier of the spawned child.
    pub fn pid(&self) -> u32 {
        #[cfg(windows)]
        {
            self.inner.pid()
        }
        #[cfg(not(windows))]
        {
            self.inner.id()
        }
    }

    /// Takes ownership of the child's stdin pipe when [`StdioMode::Piped`] was requested.
    #[cfg(windows)]
    pub fn take_stdin(&mut self) -> Option<std::fs::File> {
        self.inner.stdin.take()
    }

    /// Takes ownership of the child's stdout pipe when [`StdioMode::Piped`] was requested.
    #[cfg(windows)]
    pub fn take_stdout(&mut self) -> Option<std::fs::File> {
        self.inner.stdout.take()
    }

    /// Takes ownership of the child's stderr pipe when [`StdioMode::Piped`] was requested.
    #[cfg(windows)]
    pub fn take_stderr(&mut self) -> Option<std::fs::File> {
        self.inner.stderr.take()
    }

    /// Takes ownership of the child's stdin pipe when [`StdioMode::Piped`] was requested.
    #[cfg(not(windows))]
    pub fn take_stdin(&mut self) -> Option<std::process::ChildStdin> {
        self.inner.stdin.take()
    }

    /// Takes ownership of the child's stdout pipe when [`StdioMode::Piped`] was requested.
    #[cfg(not(windows))]
    pub fn take_stdout(&mut self) -> Option<std::process::ChildStdout> {
        self.inner.stdout.take()
    }

    /// Takes ownership of the child's stderr pipe when [`StdioMode::Piped`] was requested.
    #[cfg(not(windows))]
    pub fn take_stderr(&mut self) -> Option<std::process::ChildStderr> {
        self.inner.stderr.take()
    }

    /// Waits for the child to exit and returns its numeric exit code (`Some(0)` on success).
    pub fn wait_code(&mut self) -> io::Result<Option<i32>> {
        #[cfg(windows)]
        {
            self.inner.wait_exit_code().map(|code| Some(code as i32))
        }
        #[cfg(not(windows))]
        {
            self.inner.wait().map(|status| status.code())
        }
    }

    /// Terminates the child process immediately.
    pub fn kill(&mut self) -> io::Result<()> {
        self.inner.kill()
    }
}

/// Shared host process-spawning helper with strict handle-inheritance isolation:
/// - On Windows: uses `STARTUPINFOEXW` + `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` under `spawn_locked`
///   so only the child's explicit stdin/stdout/stderr handles are inherited (leaked sockets,
///   SQLite descriptors, and unrelated pipes are never inherited).
/// - On Unix: spawns under [`goat2_engine_api::spawn_guard::spawn_locked`] with explicit stdio and
///   the same scrubbed environment policy.
pub fn spawn_isolated_stdio_child(
    spec: &ExplicitHandleSpawnSpec,
) -> io::Result<IsolatedStdioChild> {
    #[cfg(windows)]
    {
        let inner = spawn_with_explicit_handles(spec)?;
        Ok(IsolatedStdioChild { inner })
    }
    #[cfg(not(windows))]
    {
        use goat2_engine_api::spawn_guard::NoConsoleWindow as _;
        use std::process::{Command, Stdio};

        if spec.program.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "program path must not be empty",
            ));
        }
        if spec.program.contains('\0') || spec.args.iter().any(|a| a.contains('\0')) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "command line argument contains embedded NUL byte",
            ));
        }
        let mut cmd = Command::new(&spec.program);
        cmd.no_console_window();
        cmd.args(&spec.args);
        if let Some(cwd) = &spec.cwd {
            cmd.current_dir(cwd);
        }
        let env_pairs = resolve_spec_env(spec);
        cmd.env_clear();
        for (key, value) in env_pairs {
            cmd.env(key, value);
        }
        let to_stdio = |mode: StdioMode| match mode {
            StdioMode::Null => Stdio::null(),
            StdioMode::Piped => Stdio::piped(),
        };
        cmd.stdin(to_stdio(spec.stdin))
            .stdout(to_stdio(spec.stdout))
            .stderr(to_stdio(spec.stderr));

        let inner = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())?;
        Ok(IsolatedStdioChild { inner })
    }
}

#[cfg(test)]
#[path = "win_handle_list_tests.rs"]
mod tests;
