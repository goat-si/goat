//! A Windows pseudo console (ConPTY) running one sign-in command, the Windows counterpart of the
//! Unix pseudo-terminals in `goat2-engine-claude` and `goat2-engine-acp` sign-in.
//!
//! Lifecycle (Microsoft "Creating a Pseudoconsole session"):
//! - two anonymous, non-inheritable pipes; `CreatePseudoConsole` takes the input read end and the
//!   output write end, and the host closes its copies of both at once (the console keeps its own);
//! - `CreateProcessW` with `EXTENDED_STARTUPINFO_PRESENT` and the
//!   `PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE` attribute (the attribute list lives until the call
//!   returns), `STARTF_USESTDHANDLES` with invalid standard handles so the child never inherits
//!   the host's own redirected stdio, no handle inheritance, an explicit environment block and
//!   working directory, and `CREATE_SUSPENDED`: the child joins a kill-on-close job before its
//!   first instruction runs, so a kill reaches everything it starts. A failure before the resume
//!   terminates the suspended child;
//! - the output pipe reaches end of file only after `ClosePseudoConsole`, which may wait until
//!   the console's last output is read, so it runs on its own thread once the command exited or
//!   was killed while the caller's reader keeps draining.
//!
//! The program must be an executable: a `.cmd` or `.bat` file would run through `cmd.exe`,
//! which reparses its arguments, so it is refused. Callers resolve npm shims to the program they
//! start first.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Console::{
    COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole,
};
use windows_sys::Win32::System::JobObjects::{AssignProcessToJobObject, TerminateJobObject};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, InitializeProcThreadAttributeList,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION,
    ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess,
    UpdateProcThreadAttribute, WaitForSingleObject,
};

/// What to run in the pseudo console.
pub struct Spawn<'a> {
    /// Absolute path of an executable (not `.cmd`/`.bat`).
    pub program: &'a Path,
    pub args: &'a [OsString],
    /// The child's whole environment.
    pub env: &'a [(String, String)],
    pub cwd: Option<&'a Path>,
    pub cols: u16,
    pub rows: u16,
}

/// A command running in its own pseudo console and job.
pub struct Terminal {
    console: Arc<Mutex<Option<HPCON>>>,
    input: Mutex<File>,
    output: Arc<File>,
    process: OwnedHandle,
    job: OwnedHandle,
    exited: AtomicBool,
}

/// The console's output; blocking reads end (0 or an error) once the console is closed.
pub struct Reader(Arc<File>);

impl Reader {
    pub fn read(&self, buffer: &mut [u8]) -> std::io::Result<usize> {
        (&*self.0).read(buffer)
    }
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(std::iter::once(0)).collect()
}

/// Sets `name` to `value` in an environment, replacing it whatever its case (Windows names are
/// one variable whatever their case).
pub fn set_env(env: &mut Vec<(String, String)>, name: &str, value: &str) {
    env.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
    env.push((name.to_owned(), value.to_owned()));
}

/// Drops `NODE_OPTIONS` when it would start a Node inspector, as
/// [crate::node_inspector::remove_inspector_node_options] does for a `Command`.
pub fn drop_inspector_node_options(env: &mut Vec<(String, String)>) {
    if crate::node_inspector::inspector_allowed() {
        return;
    }
    env.retain(|(name, value)| {
        !(name.eq_ignore_ascii_case("NODE_OPTIONS")
            && crate::node_inspector::node_options_mention_inspector(OsStr::new(value)))
    });
}

/// True for a program `CreateProcessW` would hand to `cmd.exe`.
pub fn is_batch_file(program: &Path) -> bool {
    program
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
}

/// Appends one argument quoted the way the Microsoft C runtime splits a command line.
pub fn push_quoted_arg(line: &mut Vec<u16>, arg: &OsStr) {
    let units: Vec<u16> = arg.encode_wide().collect();
    let needs = units.is_empty()
        || units.iter().any(|&u| {
            u == b' ' as u16 || u == b'\t' as u16 || u == b'"' as u16 || u == b'\n' as u16
        });
    if !line.is_empty() {
        line.push(b' ' as u16);
    }
    if !needs {
        line.extend_from_slice(&units);
        return;
    }
    line.push(b'"' as u16);
    let mut backslashes = 0usize;
    for &unit in &units {
        if unit == b'\\' as u16 {
            backslashes += 1;
            continue;
        }
        if unit == b'"' as u16 {
            line.extend(std::iter::repeat_n(b'\\' as u16, backslashes * 2 + 1));
        } else {
            line.extend(std::iter::repeat_n(b'\\' as u16, backslashes));
        }
        backslashes = 0;
        line.push(unit);
    }
    line.extend(std::iter::repeat_n(b'\\' as u16, backslashes * 2));
    line.push(b'"' as u16);
}

/// The `CREATE_UNICODE_ENVIRONMENT` block: `NAME=VALUE\0` entries sorted by upper-cased name,
/// then a final `\0`. Names that are empty or hold `=` or NUL are left out, as are values with NUL.
fn environment_block(env: &[(String, String)]) -> Vec<u16> {
    let mut vars: Vec<&(String, String)> = env
        .iter()
        .filter(|(name, value)| {
            !name.is_empty() && !name.contains(['=', '\0']) && !value.contains('\0')
        })
        .collect();
    vars.sort_by_key(|(name, _)| name.to_uppercase());
    let mut block = Vec::new();
    for (name, value) in vars {
        block.extend(name.encode_utf16());
        block.push(b'=' as u16);
        block.extend(value.encode_utf16());
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

fn coord(cols: u16, rows: u16) -> COORD {
    COORD {
        X: cols.clamp(1, i16::MAX as u16) as i16,
        Y: rows.clamp(1, i16::MAX as u16) as i16,
    }
}

fn pipe() -> std::io::Result<(OwnedHandle, OwnedHandle)> {
    let mut read: HANDLE = std::ptr::null_mut();
    let mut write: HANDLE = std::ptr::null_mut();
    // SAFETY: out-pointers to locals; null attributes make both ends non-inheritable.
    if unsafe { CreatePipe(&mut read, &mut write, std::ptr::null(), 0) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: CreatePipe returned two new handles owned only here.
    Ok(unsafe {
        (
            OwnedHandle::from_raw_handle(read),
            OwnedHandle::from_raw_handle(write),
        )
    })
}

/// Closes the console on its own thread (once): the caller's reader may still be draining output.
fn close_console(console: &Arc<Mutex<Option<HPCON>>>) {
    let taken = console.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(hpc) = taken {
        std::thread::spawn(move || {
            // SAFETY: the console was created by this module and is closed exactly once.
            unsafe { ClosePseudoConsole(hpc) };
        });
    }
}

/// The attribute list buffer, deleted when dropped (after `CreateProcessW` returned).
struct AttributeList {
    buffer: Vec<usize>,
}

impl AttributeList {
    fn with_console(hpc: HPCON) -> std::io::Result<Self> {
        let mut size = 0usize;
        // SAFETY: a size query with a null list; it fails with the required size.
        unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut size) };
        if size == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut list = Self {
            buffer: vec![0usize; size.div_ceil(std::mem::size_of::<usize>())],
        };
        // SAFETY: the buffer holds at least `size` bytes, aligned for pointers.
        if unsafe { InitializeProcThreadAttributeList(list.as_ptr(), 1, 0, &mut size) } == 0 {
            list.buffer.clear();
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: the pseudo console attribute takes the HPCON value itself as lpValue.
        if unsafe {
            UpdateProcThreadAttribute(
                list.as_ptr(),
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                hpc as *const core::ffi::c_void,
                std::mem::size_of::<HPCON>(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        Ok(list)
    }

    fn as_ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.buffer.as_mut_ptr().cast()
    }
}

impl Drop for AttributeList {
    fn drop(&mut self) {
        if !self.buffer.is_empty() {
            // SAFETY: the list was initialized by InitializeProcThreadAttributeList.
            unsafe { DeleteProcThreadAttributeList(self.as_ptr()) };
        }
    }
}

impl Terminal {
    pub fn spawn(spec: &Spawn<'_>) -> std::io::Result<Self> {
        if !spec.program.is_absolute() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "the sign-in program must be an absolute path",
            ));
        }
        if is_batch_file(spec.program) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "a .cmd or .bat sign-in program is not started (it would run through cmd.exe)",
            ));
        }
        // Non-inheritable handles, made under the spawn lock like every pipe the host creates.
        let (input_read, input_write) = crate::spawn_guard::create_locked(pipe)?;
        let (output_read, output_write) = crate::spawn_guard::create_locked(pipe)?;
        let mut hpc: HPCON = 0;
        // SAFETY: both pipe ends are live; the console duplicates what it keeps.
        let created = unsafe {
            CreatePseudoConsole(
                coord(spec.cols, spec.rows),
                input_read.as_raw_handle(),
                output_write.as_raw_handle(),
                0,
                &mut hpc,
            )
        };
        drop(input_read);
        drop(output_write);
        if created < 0 {
            return Err(std::io::Error::from_raw_os_error(created));
        }
        let console = Arc::new(Mutex::new(Some(hpc)));
        let output = Arc::new(File::from(output_read));
        let result = Self::start(spec, hpc).map(|(process, job)| Self {
            console: console.clone(),
            input: Mutex::new(File::from(input_write)),
            output: output.clone(),
            process,
            job,
            exited: AtomicBool::new(false),
        });
        if result.is_err() {
            close_console(&console);
        }
        result
    }

    fn start(spec: &Spawn<'_>, hpc: HPCON) -> std::io::Result<(OwnedHandle, OwnedHandle)> {
        let mut attributes = AttributeList::with_console(hpc)?;
        let mut line = Vec::new();
        push_quoted_arg(&mut line, spec.program.as_os_str());
        for arg in spec.args {
            push_quoted_arg(&mut line, arg);
        }
        line.push(0);
        let application = wide(spec.program.as_os_str());
        let environment = environment_block(spec.env);
        let cwd = spec.cwd.map(|dir| wide(dir.as_os_str()));
        // SAFETY: plain data; zero is a valid initial state for both structures.
        let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
        startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = INVALID_HANDLE_VALUE;
        startup.StartupInfo.hStdOutput = INVALID_HANDLE_VALUE;
        startup.StartupInfo.hStdError = INVALID_HANDLE_VALUE;
        startup.lpAttributeList = attributes.as_ptr();
        let mut info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: every pointer is to a NUL-terminated buffer or structure that outlives the call;
        // the command line buffer is mutable as CreateProcessW requires.
        let ok = unsafe {
            CreateProcessW(
                application.as_ptr(),
                line.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED,
                environment.as_ptr().cast(),
                cwd.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
                &startup.StartupInfo,
                &mut info,
            )
        };
        drop(attributes);
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: CreateProcessW returned two new handles owned only here.
        let process = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
        let thread = unsafe { OwnedHandle::from_raw_handle(info.hThread) };
        let terminate = |error: std::io::Error| {
            // SAFETY: the suspended child is ours and has run nothing yet.
            unsafe {
                TerminateProcess(process.as_raw_handle(), 1);
                WaitForSingleObject(process.as_raw_handle(), 5_000);
            }
            error
        };
        let job = crate::windows_job::new_kill_on_close_job().map_err(terminate)?;
        // SAFETY: both handles are live.
        if unsafe { AssignProcessToJobObject(job.as_raw_handle(), process.as_raw_handle()) } == 0 {
            return Err(terminate(std::io::Error::last_os_error()));
        }
        // SAFETY: the primary thread of the suspended child.
        if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
            let error = std::io::Error::last_os_error();
            // SAFETY: the job holds only this child.
            unsafe { TerminateJobObject(job.as_raw_handle(), 1) };
            return Err(error);
        }
        Ok((process, job))
    }

    pub fn reader(&self) -> Reader {
        Reader(self.output.clone())
    }

    pub fn write(&self, data: &[u8]) -> std::io::Result<()> {
        let mut input = self.input.lock().unwrap_or_else(|e| e.into_inner());
        input.write_all(data)?;
        input.flush()
    }

    pub fn resize(&self, cols: u16, rows: u16) -> std::io::Result<()> {
        let console = self.console.lock().unwrap_or_else(|e| e.into_inner());
        let Some(hpc) = *console else {
            return Err(std::io::Error::other("the pseudo console is closed"));
        };
        // SAFETY: a live pseudo console created by this module.
        let result = unsafe { ResizePseudoConsole(hpc, coord(cols, rows)) };
        if result < 0 {
            return Err(std::io::Error::from_raw_os_error(result));
        }
        Ok(())
    }

    /// The exit code once the command exited; the console is then closed so the output ends.
    pub fn try_wait(&self) -> Option<Option<i32>> {
        // SAFETY: a live process handle; a zero timeout only polls.
        if unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) } != WAIT_OBJECT_0 {
            return None;
        }
        let mut code = 0u32;
        // SAFETY: as above, with an out-pointer to a local.
        let read = unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &mut code) } != 0;
        self.exited.store(true, Ordering::SeqCst);
        close_console(&self.console);
        Some(read.then_some(code as i32))
    }

    /// Ends the command and everything it started (its job), then closes the console.
    pub fn kill(&self) {
        // SAFETY: the job holds this command's processes only.
        unsafe { TerminateJobObject(self.job.as_raw_handle(), 1) };
        close_console(&self.console);
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if !self.exited.load(Ordering::SeqCst) {
            // SAFETY: as in `kill`; the job handle closes after this and kills on close too.
            unsafe { TerminateJobObject(self.job.as_raw_handle(), 1) };
        }
        close_console(&self.console);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quoted(args: &[&str]) -> String {
        let mut line = Vec::new();
        for arg in args {
            push_quoted_arg(&mut line, OsStr::new(arg));
        }
        String::from_utf16(&line).unwrap()
    }

    #[test]
    fn arguments_are_quoted_for_the_c_runtime() {
        assert_eq!(quoted(&["a", "b c", ""]), r#"a "b c" """#);
        assert_eq!(quoted(&[r#"say "hi""#]), r#""say \"hi\"""#);
        assert_eq!(quoted(&[r"C:\dir with space\"]), r#""C:\dir with space\\""#);
        assert_eq!(quoted(&["a&b|c^d%e%"]), "a&b|c^d%e%", "no shell reads it");
    }

    #[test]
    fn batch_files_are_recognised() {
        assert!(is_batch_file(Path::new(r"C:\x\claude.CMD")));
        assert!(is_batch_file(Path::new(r"C:\x\run.bat")));
        assert!(!is_batch_file(Path::new(r"C:\x\claude.exe")));
    }

    fn system32(name: &str) -> std::path::PathBuf {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        Path::new(&root).join("System32").join(name)
    }

    fn read_until(reader: &Reader, needle: &str) -> String {
        let mut text = String::new();
        let mut buffer = [0u8; 4096];
        while let Ok(read) = reader.read(&mut buffer) {
            if read == 0 {
                break;
            }
            text.push_str(&String::from_utf8_lossy(&buffer[..read]));
            if text.contains(needle) {
                break;
            }
        }
        text
    }

    #[test]
    fn a_command_runs_in_the_console_and_its_output_ends_after_exit() {
        let env: Vec<(String, String)> = std::env::vars().collect();
        let args = [
            OsString::from("/d"),
            OsString::from("/c"),
            OsString::from("echo goat-conpty-ok& exit 7"),
        ];
        let terminal = Terminal::spawn(&Spawn {
            program: &system32("cmd.exe"),
            args: &args,
            env: &env,
            cwd: None,
            cols: 100,
            rows: 30,
        })
        .unwrap();
        let reader = terminal.reader();
        let drain = std::thread::spawn(move || read_until(&reader, "\u{0}never"));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let code = loop {
            if let Some(code) = terminal.try_wait() {
                break code;
            }
            assert!(std::time::Instant::now() < deadline, "the command exits");
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert_eq!(code, Some(7));
        let text = drain.join().unwrap();
        assert!(text.contains("goat-conpty-ok"), "{text:?}");
    }

    #[test]
    fn input_reaches_the_command_and_kill_ends_it() {
        let env: Vec<(String, String)> = std::env::vars().collect();
        let args = [
            OsString::from("/d"),
            OsString::from("/q"),
            OsString::from("/k"),
        ];
        let terminal = Terminal::spawn(&Spawn {
            program: &system32("cmd.exe"),
            args: &args,
            env: &env,
            cwd: None,
            cols: 80,
            rows: 24,
        })
        .unwrap();
        terminal.resize(120, 40).unwrap();
        terminal.write(b"echo typed-through-conpty\r").unwrap();
        let reader = terminal.reader();
        let text = read_until(&reader, "typed-through-conpty\r\n");
        assert!(text.contains("typed-through-conpty"), "{text:?}");
        let drain = std::thread::spawn(move || read_until(&reader, "\u{0}never"));
        terminal.kill();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while terminal.try_wait().is_none() {
            assert!(
                std::time::Instant::now() < deadline,
                "kill ends the command"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        drain.join().unwrap();
    }

    #[test]
    fn batch_and_relative_programs_are_refused() {
        let env: Vec<(String, String)> = Vec::new();
        for program in [Path::new(r"C:\x\claude.cmd"), Path::new("claude.exe")] {
            let refused = Terminal::spawn(&Spawn {
                program,
                args: &[],
                env: &env,
                cwd: None,
                cols: 80,
                rows: 24,
            });
            assert_eq!(
                refused.err().map(|e| e.kind()),
                Some(std::io::ErrorKind::InvalidInput)
            );
        }
    }
}
