//! Shared child-process utilities: bounded front-trimming stderr tails and process-group guards.

mod app_image_env;
mod env_scrub;
pub use app_image_env::{APP_IMAGE_NAMES, app_image_env_edits};
pub use env_scrub::*;

/// Default byte cap kept by [StderrTail] (64 KiB).
pub const DEFAULT_STDERR_TAIL_BYTES: usize = 64 * 1024;

/// GOAT 2 host-runtime environment variables that bind a process to a running GOAT 2 host/app
/// instance (UI/passkey tokens, data directory, port, owner identity, bundled helpers, CUA
/// driver/helper paths). Child agents, terminals, setup scripts, and isolated test hosts must
/// never inherit these from an enclosing GOAT 2 session.
pub const HOST_RUNTIME_ENV_KEYS: &[&str] = &[
    "GOAT2_HOST_TOKEN",
    "GOAT2_PASSKEY_BRIDGE_TOKEN",
    "GOAT2_PASSKEY_BRIDGE_SOCKET",
    "GOAT2_PASSKEY_HELPER",
    "GOAT2_DATA_DIR",
    "GOAT2_HOME",
    "GOAT2_HOST_PORT",
    // Optional webhook ingress listener. A child host keeps its own address.
    "GOAT2_WEBHOOK_LISTEN_ADDR",
    // Where this host's artifact links listen, and their public address.
    "GOAT2_ARTIFACT_SHARE_LISTEN_ADDR",
    "GOAT2_ARTIFACTS_PUBLISH_ENDPOINT",
    "GOAT2_HOST_OWNER",
    "GOAT2_APP_OWNER_ID",
    "GOAT2_SERVICE_UNIT",
    "GOAT2_SHELL_ENV",
    "GOAT2_ENGINE_HELPER_ENTRY",
    "GOAT2_ENGINE_HELPER_NODE",
    "GOAT2_ENGINE_HELPER_RUN_AS_NODE",
    // The NODE_OPTIONS the retired engine helper handed its children. The GOAT2_ENGINE_HELPER_* names and this one
    // stay for one release after Node Exit EH-2 deleted the helper: an older desktop app can still set them.
    "GOAT2_HELPER_CHILD_NODE_OPTIONS",
    "GOAT2_FORGE_HELPER_ENTRY",
    "GOAT2_FORGE_HELPER_NODE",
    "GOAT2_FORGE_HELPER_RUN_AS_NODE",
    "GOAT2_SPEECH_ENGINE_DIR",
    "GOAT2_CUA_HELPER",
    "GOAT2_CUA_DRIVER",
    // SB-04: this host's reclaim times; a host an agent starts keeps its own defaults.
    "GOAT2_ENGINE_IDLE_RECLAIM_FOCUSED_SECS",
    "GOAT2_ENGINE_IDLE_RECLAIM_UNFOCUSED_SECS",
    // This host's telemetry collector and its credentials (goat2-host-diagnostics `otlp`).
    "GOAT2_OTLP_ENDPOINT",
    "GOAT2_OTLP_HEADERS",
    // This host's idle timeout for emulators it booted (goat2-host-device `emulator_idle`).
    "GOAT2_EMULATOR_IDLE_TIMEOUT_SECS",
    "GOAT_DISCORD_BOT_MENTIONS",
    // This host's pause after a browser write (goat2-host-screen screen/tabs/pace.rs).
    "GOAT2_BROWSER_PACE_MS",
    // GOAT 1 set these in its terminals and scripts. GOAT 2 no longer sets them, so a value inherited from there
    // would name another project's folder.
    "T3CODE_PROJECT_ROOT",
    "T3CODE_WORKTREE_PATH",
];

/// Returns `true` when `name` matches one of [HOST_RUNTIME_ENV_KEYS] (ASCII case-insensitive).
pub fn is_host_runtime_env_key(name: &str) -> bool {
    HOST_RUNTIME_ENV_KEYS
        .iter()
        .any(|key| key.eq_ignore_ascii_case(name))
}

/// The folder of the running executable with symlinks resolved. A headless install links
/// `~/.local/bin/goat2-host` to `<prefix>/versions/<v>/goat2-host`, and the pieces the server archive ships
/// (scripts/release/release-types.ts requiredServerArchiveEntries) sit beside the real file.
pub fn current_exe_dir() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    exe.parent().map(std::path::Path::to_path_buf)
}

/// A Node helper shipped beside the host in a server install: `<dir>/<helper>/dist/main.js`. The desktop app
/// passes its own copy through `GOAT2_<HELPER>_HELPER_ENTRY` instead, which callers check first.
pub fn bundled_helper_entry(dir: &std::path::Path, helper: &str) -> Option<std::path::PathBuf> {
    let entry = dir.join(helper).join("dist").join("main.js");
    entry.is_file().then_some(entry)
}

/// The V8 old-space ceiling for one of GOAT's own Node helpers (PERF-P1-04), as a command-line flag that goes
/// before the helper's entry. Without it a helper may grow to V8's default ceiling, which scales with the
/// machine's memory (2,144 MB for Node 26 on a 15 GB Linux machine, 4,192 MB for Electron as Node). The flag rides
/// on the command line because the desktop app's Electron fuses turn
/// `NODE_OPTIONS` off (apps/desktop/scripts/set-electron-fuses.ts), while Electron as Node still reads V8 flags
/// from its arguments. A helper that reaches the ceiling ends with V8's out-of-memory error and its caller's
/// crash handling applies (the forge helper is started again).
pub fn node_heap_limit_arg(megabytes: u32) -> std::ffi::OsString {
    format!("--max-old-space-size={megabytes}").into()
}

/// Bounded byte tail of a child process's stderr (front-trimmed on overflow).
///
/// Once the front has been cut, [StderrTail::text] starts from the first whole line so a cut
/// through the middle of a credential can never leave an unrecognized tail behind.
#[derive(Debug, Clone)]
pub struct StderrTail {
    bytes: Vec<u8>,
    max_bytes: usize,
    /// The front was cut: the leading partial line is dropped by [Self::text].
    truncated: bool,
}

impl Default for StderrTail {
    fn default() -> Self {
        Self::with_max_bytes(DEFAULT_STDERR_TAIL_BYTES)
    }
}

impl StderrTail {
    /// Creates an empty tail capped at `max_bytes` bytes.
    pub fn with_max_bytes(max_bytes: usize) -> Self {
        Self {
            bytes: Vec::new(),
            max_bytes,
            truncated: false,
        }
    }

    /// Appends `chunk`, trimming the front when the buffer exceeds `max_bytes`.
    pub fn push(&mut self, chunk: &[u8]) {
        self.bytes.extend_from_slice(chunk);
        if self.bytes.len() > self.max_bytes {
            let cut = self.bytes.len() - self.max_bytes;
            self.bytes.drain(..cut);
            self.truncated = true;
        }
    }

    /// Whether earlier bytes have been trimmed from the front.
    pub fn is_truncated(&self) -> bool {
        self.truncated
    }

    /// The kept stderr; once the front was cut, starts at the first whole line.
    pub fn text(&self) -> String {
        let bytes = if self.truncated {
            self.bytes
                .iter()
                .position(|b| *b == b'\n')
                .map_or(&[][..], |i| &self.bytes[i + 1..])
        } else {
            &self.bytes[..]
        };
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// Outcome of reading one length-bounded `\n`-terminated line via [read_capped_line].
#[derive(Debug, PartialEq, Eq)]
pub enum CappedLine {
    /// A complete line (with trailing `\n` / `\r\n` stripped) within `max_bytes`.
    Line(String),
    /// More than `max_bytes` arrived before `\n` (or EOF). The reader is left positioned within
    /// the oversized line (never past its terminating `\n`), so callers may either abort
    /// immediately or call [discard_until_newline] to resume at the next line.
    TooLong,
    /// End of stream reached before any bytes of a new line.
    Eof,
}

/// Read one `\n`-terminated line up to `max_bytes` without allocating past `max_bytes`.
///
/// Returns [CappedLine::TooLong] as soon as more than `max_bytes` arrive before a newline (even
/// when no newline is ever sent), keeping memory strictly bounded. On [CappedLine::TooLong], the
/// reader is left before the oversized line's `\n` so callers can abort immediately or call
/// [discard_until_newline] before reading the next line.
pub async fn read_capped_line<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> std::io::Result<CappedLine> {
    use tokio::io::AsyncBufReadExt;
    let mut buf = Vec::new();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(CappedLine::Eof);
            }
            if buf.len() > max_bytes {
                return Ok(CappedLine::TooLong);
            }
            return Ok(CappedLine::Line(String::from_utf8_lossy(&buf).into_owned()));
        }
        if let Some(nl) = available.iter().position(|&b| b == b'\n') {
            let mut content = &available[..nl];
            if content.last() == Some(&b'\r') {
                content = &content[..content.len() - 1];
            } else if nl == 0 && buf.last() == Some(&b'\r') {
                buf.pop();
            }
            if buf.len() + content.len() > max_bytes {
                // Leave `\n` in the reader so `discard_until_newline` always terminates on this
                // exact line rather than consuming the following line.
                reader.consume(nl);
                return Ok(CappedLine::TooLong);
            }
            buf.extend_from_slice(content);
            reader.consume(nl + 1);
            return Ok(CappedLine::Line(String::from_utf8_lossy(&buf).into_owned()));
        }
        // Allow one extra trailing `\r` in case the next chunk begins with `\n` (`\r\n` split).
        let limit = if available.last() == Some(&b'\r') {
            max_bytes + 1
        } else {
            max_bytes
        };
        if buf.len() + available.len() > limit {
            let n = available.len();
            reader.consume(n);
            return Ok(CappedLine::TooLong);
        }
        buf.extend_from_slice(available);
        let n = available.len();
        reader.consume(n);
    }
}

/// Discard bytes from `reader` through the next `\n` (or EOF) without allocating.
///
/// Pair with [read_capped_line] after [CappedLine::TooLong] when the caller wants to skip an
/// oversized line and continue parsing subsequent lines.
pub async fn discard_until_newline<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
) -> std::io::Result<()> {
    use tokio::io::AsyncBufReadExt;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return Ok(());
        }
        if let Some(nl) = available.iter().position(|&b| b == b'\n') {
            reader.consume(nl + 1);
            return Ok(());
        }
        let n = available.len();
        reader.consume(n);
    }
}

/// Drain `reader` to EOF with a fixed 4 KiB buffer so a verbose child never receives `SIGPIPE`
/// or blocks on a full pipe, while keeping memory bounded on unbounded output.
pub async fn drain_to_eof<R: tokio::io::AsyncRead + Unpin>(mut reader: R) {
    use tokio::io::AsyncReadExt;
    let mut discard = [0u8; 4096];
    while matches!(reader.read(&mut discard).await, Ok(n) if n > 0) {}
}

/// Appends `chunk` onto `current`, front-trimming to at most `max_chars` Unicode scalar values.
pub fn append_char_tail(current: &mut String, chunk: &str, max_chars: usize) {
    current.push_str(chunk);
    let chars = current.chars().count();
    if chars > max_chars {
        let cut = current
            .char_indices()
            .nth(chars - max_chars)
            .map(|(i, _)| i)
            .unwrap_or(0);
        current.drain(..cut);
    }
}

/// Kills a child's process group with `SIGKILL` when dropped while armed (Unix; no-op elsewhere).
///
/// Use with a child started via `CommandExt::process_group(0)` so a timeout, cancellation, or
/// early return never leaves helper/hook descendants running. Disarm once the leader is reaped so
/// a reused pgid is never signalled.
#[derive(Debug)]
pub struct GroupGuard {
    pub pgid: Option<u32>,
}

impl GroupGuard {
    /// Arms a guard for `pgid` (typically `child.id()`).
    pub fn new(pgid: Option<u32>) -> Self {
        Self { pgid }
    }

    /// Sends `SIGKILL` to the process group if armed (Unix).
    pub fn kill(&self) {
        #[cfg(unix)]
        if let Some(pgid) = self.pgid
            && pgid > 0
            && let Ok(pid) = libc::pid_t::try_from(pgid)
        {
            // SAFETY: signals the process group created for our unreaped child (process_group(0)).
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
    }

    /// Disarms the guard without signalling (call once the leader has been reaped).
    pub fn disarm(&mut self) {
        self.pgid = None;
    }

    /// Signals the process group now and disarms so subsequent drops do not re-signal it.
    pub fn kill_now(&mut self) {
        self.kill();
        self.disarm();
    }
}

impl Drop for GroupGuard {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Lower a just-spawned child's CPU priority to the calling thread's priority plus `nice`
/// (clamped to -20..=19), from the host right after the spawn. Never above the calling thread's own: macOS goes
/// down to 20, and refuses to raise a child from there to 19.
///
/// Use this instead of a `Command::pre_exec` hook: any hook makes std fork and exec instead of
/// `posix_spawn`, and on macOS a fork while another host thread is inside a libSystem
/// once-initializer (libnotify, reached through `getpwuid_r` and name lookups) aborts the forked
/// child in `_notify_fork_child` (SIGKILL) before exec (goat2-engine-acp `process.rs`).
///
/// Not atomic: between the spawn and this call the child runs at the host's priority. On macOS
/// the call then applies to the whole process; on Linux the nice value is per thread, so threads
/// or children the child makes in those microseconds keep the host's priority. A child that has
/// already exited (`ESRCH`) has nothing left to lower.
#[cfg(unix)]
pub fn lower_spawned_priority(pid: u32, nice: i32) -> std::io::Result<()> {
    // SAFETY: plain syscalls on the calling thread and our own just-spawned child. getpriority can
    // legitimately return -1, so errno is cleared first and read back.
    unsafe {
        *errno_location() = 0;
        let current = libc::getpriority(libc::PRIO_PROCESS, 0);
        if current == -1 && *errno_location() != 0 {
            return Err(std::io::Error::last_os_error());
        }
        let target = (current + nice).clamp(-20, 19).max(current);
        if libc::setpriority(libc::PRIO_PROCESS, pid as libc::id_t, target) != 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::ESRCH) {
                return Err(error);
            }
        }
    }
    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
unsafe fn errno_location() -> *mut libc::c_int {
    unsafe { libc::__error() }
}

/// A file holding `payload`, close-on-exec from the moment it exists and with no name left, to
/// hand to one child as its stdin through spawn file actions (goat2-host `sandbox.rs`).
/// Linux: a memfd at offset 0, sealed against writes, resizing and further seals, so even a reopen
/// through `/proc/<pid>/fd` cannot write. Elsewhere: [private_payload_file], which a reader maps
/// (`goat2_sandbox::read_policy_from_fd`), as macOS has no read(2) on it.
#[cfg(unix)]
pub fn sealed_payload_file(payload: &[u8]) -> std::io::Result<std::fs::File> {
    #[cfg(target_os = "linux")]
    {
        use std::io::{Seek, Write};
        use std::os::fd::FromRawFd;
        // SAFETY: memfd_create returns a new descriptor (or -1) that only this function owns.
        let fd = unsafe {
            libc::memfd_create(
                c"goat2-payload".as_ptr(),
                libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
            )
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `fd` is fresh and owned here.
        let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
        file.write_all(payload)?;
        let seals =
            libc::F_SEAL_WRITE | libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_SEAL;
        // SAFETY: adds seals to the memfd owned above.
        if unsafe {
            libc::fcntl(
                std::os::fd::AsRawFd::as_raw_fd(&file),
                libc::F_ADD_SEALS,
                seals,
            )
        } < 0
        {
            return Err(std::io::Error::last_os_error());
        }
        file.rewind()?;
        Ok(file)
    }
    #[cfg(not(target_os = "linux"))]
    {
        private_payload_file(payload)
    }
}

/// [sealed_payload_file] off Linux (macOS has no memfd, and std's pipe gets CLOEXEC in a second
/// call there): a POSIX shared-memory object, created O_CREAT|O_EXCL with mode 0, unlinked at once,
/// sized and filled through a mapping of the creating descriptor. Why nobody else gets it, from
/// XNU `bsd/kern/posix_shm.c`: shm_open sets close-on-exec before the descriptor enters the table,
/// so no child spawned meanwhile inherits it; `pshm_access` applies the mode bits to every caller
/// but root, the owner included, so while the name exists any other shm_open of it fails EACCES;
/// and a shm object has no chmod, so (unlike a mode-0 file) nobody can open it up first. After the
/// unlink no name is left. A process of the same user can only learn the name (proc_pidfdinfo) or
/// unlink it early, which changes nothing for this descriptor. Holders: this process until the
/// spawn, then the child, which is the trusted launcher (it gets this read-write descriptor; it maps
/// it read-only and closes it before exec). The size is rounded up to a page with zero bytes.
#[cfg(all(unix, any(not(target_os = "linux"), test)))]
fn private_payload_file(payload: &[u8]) -> std::io::Result<std::fs::File> {
    private_payload_shm(payload, |_, _| {})
}

/// [private_payload_file], calling `while_named` with the name and descriptor between the creation
/// and the unlink (tests probe the window with it).
#[cfg(all(unix, any(not(target_os = "linux"), test)))]
fn private_payload_shm(
    payload: &[u8],
    while_named: impl FnOnce(&std::ffi::CStr, std::os::fd::RawFd),
) -> std::io::Result<std::fs::File> {
    use std::io::Read;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::fs::MetadataExt;
    if payload.is_empty() {
        return Err(std::io::Error::other("an empty payload"));
    }
    let mode: libc::c_uint = 0;
    let mut attempts = 0;
    let (file, name) = loop {
        let mut random = [0u8; 12];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
        let hex: String = random.iter().map(|b| format!("{b:02x}")).collect();
        // 29 bytes: macOS allows 31 (PSHMNAMLEN).
        let name = std::ffi::CString::new(format!("/g2p-{hex}"))
            .map_err(|_| std::io::Error::other("a payload name with NUL"))?;
        // SAFETY: a valid C string; the descriptor returned (or -1) is owned below.
        let fd = unsafe {
            libc::shm_open(
                name.as_ptr(),
                libc::O_RDWR | libc::O_CREAT | libc::O_EXCL,
                mode,
            )
        };
        if fd >= 0 {
            // SAFETY: `fd` is fresh and owned here.
            break (unsafe { std::fs::File::from_raw_fd(fd) }, name);
        }
        let error = std::io::Error::last_os_error();
        attempts += 1;
        if error.raw_os_error() != Some(libc::EEXIST) || attempts == 8 {
            return Err(error);
        }
    };
    while_named(&name, file.as_raw_fd());
    // SAFETY: a valid C string. ENOENT: someone of this user unlinked it first; this descriptor
    // still holds the object.
    if unsafe { libc::shm_unlink(name.as_ptr()) } != 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ENOENT) {
            return Err(error);
        }
    }
    // SAFETY: reads the flags of the live descriptor owned above.
    let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFD) };
    // SAFETY: plain syscall without arguments.
    let uid = unsafe { libc::geteuid() };
    let meta = file.metadata()?;
    if flags & libc::FD_CLOEXEC == 0 || meta.uid() != uid || meta.mode() & 0o7777 != 0 {
        return Err(std::io::Error::other(
            "the payload object is not private (close-on-exec, owner, mode 0)",
        ));
    }
    file.set_len(payload.len() as u64)?;
    // SAFETY: maps `payload.len()` bytes of the object just sized to that length, writes them and
    // unmaps; the mapping is not used after munmap.
    unsafe {
        let map = libc::mmap(
            std::ptr::null_mut(),
            payload.len(),
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED,
            file.as_raw_fd(),
            0,
        );
        if map == libc::MAP_FAILED {
            return Err(std::io::Error::last_os_error());
        }
        std::ptr::copy_nonoverlapping(payload.as_ptr(), map.cast::<u8>(), payload.len());
        libc::munmap(map, payload.len());
    }
    Ok(file)
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios"))))]
unsafe fn errno_location() -> *mut libc::c_int {
    unsafe { libc::__errno_location() }
}

/// The folder a child is about to start in, checked before the spawn. A spawn whose chdir fails
/// reports ENOENT under the program's name ("spawn codex: No such file or directory"), which reads
/// as a missing program; v1 names the folder instead (`spawnFailureMessage` CwdInaccessible,
/// spawnFailure.ts:130-144). None (the parent's folder) is never checked.
pub fn check_working_folder(cwd: Option<&std::path::Path>) -> std::io::Result<()> {
    let Some(cwd) = cwd else {
        return Ok(());
    };
    let unusable = |kind, detail: String| {
        let folder = cwd.display();
        let message =
            format!("the working folder {folder} cannot be used on this machine: {detail}");
        Err(std::io::Error::new(kind, message))
    };
    match std::fs::metadata(cwd) {
        Ok(meta) if meta.is_dir() => Ok(()),
        Ok(_) => unusable(
            std::io::ErrorKind::NotADirectory,
            "it is not a folder".into(),
        ),
        Err(error) => unusable(error.kind(), error.to_string()),
    }
}

#[cfg(test)]
mod working_folder_tests {
    // goat2_server_full_archive: the helpers a server install ships are found beside the host.
    #[test]
    fn helpers_beside_the_host_are_found_only_when_present() {
        let dir = std::env::temp_dir().join(format!("goat2-bundled-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(super::bundled_helper_entry(&dir, "engine-helper"), None);
        let entry = dir.join("engine-helper").join("dist").join("main.js");
        std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
        std::fs::write(&entry, b"// helper").unwrap();
        assert_eq!(
            super::bundled_helper_entry(&dir, "engine-helper"),
            Some(entry)
        );
        assert_eq!(super::bundled_helper_entry(&dir, "absent-helper"), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    use super::check_working_folder;

    // goat2_engine_spawn_path: a missing working folder is named, never blamed on the program.
    #[test]
    fn a_missing_or_non_folder_working_folder_is_named() {
        struct RemoveOnDrop(std::path::PathBuf);
        impl Drop for RemoveOnDrop {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = std::env::temp_dir().join(format!("goat2-working-folder-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let guard = RemoveOnDrop(dir);
        let dir = guard.0.as_path();
        assert!(check_working_folder(None).is_ok());
        assert!(check_working_folder(Some(dir)).is_ok());
        let gone = dir.join("gone");
        let error = check_working_folder(Some(&gone)).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
        let expected = format!(
            "the working folder {} cannot be used on this machine:",
            gone.display()
        );
        assert!(error.to_string().starts_with(&expected), "{error}");
        let file = dir.join("file");
        std::fs::write(&file, b"x").unwrap();
        let error = check_working_folder(Some(&file)).unwrap_err();
        assert!(error.to_string().ends_with("it is not a folder"), "{error}");
        assert!(
            error.raw_os_error().is_none(),
            "a described error, never a bare OS error"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // PERF-P1-04: the flag is spelled the way Node reads it. Runs the machine's node (every lane machine and CI
    // job has one, and goat2-engine-sdk's tests need it too); its heap ceiling drops from the default (2,144 MB or
    // more) to about 256 MB plus the young generation.
    #[test]
    fn node_reads_the_helper_heap_limit_flag() {
        let output = std::process::Command::new("node")
            .arg(node_heap_limit_arg(256))
            .args([
                "-e",
                "process.stdout.write(String(require('v8').getHeapStatistics().heap_size_limit))",
            ])
            .output()
            .expect("node on PATH");
        assert!(output.status.success(), "{output:?}");
        let limit: u64 = String::from_utf8_lossy(&output.stdout)
            .trim()
            .parse()
            .unwrap();
        assert!(
            (256 << 20..512 << 20).contains(&limit),
            "heap limit {limit} bytes"
        );
    }

    #[test]
    fn a_cut_stderr_tail_starts_at_a_whole_line() {
        let mut tail = StderrTail::default();
        tail.push(b"one\ntwo\n");
        assert!(!tail.is_truncated());
        assert_eq!(tail.text(), "one\ntwo\n");

        let mut tail = StderrTail::default();
        tail.push(b"sk-proj-SECRETPREFIX");
        tail.push(&vec![b'x'; DEFAULT_STDERR_TAIL_BYTES - 10]);
        tail.push(b"\nlast line\n");
        assert!(tail.is_truncated());
        assert_eq!(tail.text(), "last line\n");
    }

    #[test]
    fn append_char_tail_keeps_last_unicode_chars() {
        let mut buf = String::new();
        append_char_tail(&mut buf, "abcdef", 4);
        assert_eq!(buf, "cdef");
        append_char_tail(&mut buf, "bé", 4);
        assert_eq!(buf, "efbé");
    }

    #[test]
    fn group_guard_disarms_cleanly() {
        let mut guard = GroupGuard::new(None);
        guard.kill();
        guard.kill_now();
        assert_eq!(guard.pgid, None);
    }

    /// The handed-over file is CLOEXEC and maps to the payload (macOS: zero padding after it); on
    /// Linux a holder also reads it but cannot write, resize, or reopen it writable through /proc.
    #[cfg(unix)]
    #[test]
    fn sealed_payload_file_reads_back_and_refuses_changes() {
        use std::os::fd::AsRawFd;
        let copy = sealed_payload_file(b"{\"policy\":1}").unwrap();
        // SAFETY: reads the flags of a live descriptor.
        let flags = unsafe { libc::fcntl(copy.as_raw_fd(), libc::F_GETFD) };
        assert_eq!(flags & libc::FD_CLOEXEC, libc::FD_CLOEXEC);
        let mut text = mapped(&copy);
        while text.last() == Some(&0) {
            text.pop();
        }
        assert_eq!(text, b"{\"policy\":1}");
        #[cfg(target_os = "linux")]
        {
            use std::io::{Read, Write};
            assert!((&copy).write(b"x").is_err());
            assert!(copy.set_len(0).is_err());
            if let Ok(mut reopened) = std::fs::OpenOptions::new()
                .write(true)
                .open(format!("/proc/self/fd/{}", copy.as_raw_fd()))
            {
                assert!(reopened.write(b"x").is_err());
            }
            let mut read = String::new();
            (&copy).read_to_string(&mut read).unwrap();
            assert_eq!(read, "{\"policy\":1}");
        }
    }

    /// The whole object as the launcher sees it (a mapping: macOS has no read(2) on shm).
    #[cfg(unix)]
    fn mapped(file: &std::fs::File) -> Vec<u8> {
        use std::os::fd::AsRawFd;
        let len = file.metadata().unwrap().len() as usize;
        // SAFETY: maps `len` bytes of a live descriptor read-only, copies them and unmaps.
        unsafe {
            let map = libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                0,
            );
            assert_ne!(map, libc::MAP_FAILED, "{}", std::io::Error::last_os_error());
            let bytes = std::slice::from_raw_parts(map.cast::<u8>(), len).to_vec();
            libc::munmap(map, len);
            bytes
        }
    }

    /// The macOS form: small and large payloads arrive whole (zero padding after), CLOEXEC, mode 0,
    /// no name left; while the name exists, nobody (this user included) can open it by name, for
    /// writing, reading or with O_CREAT. A mode-0 file failed this: the same user could chmod it
    /// and open it before the unlink (review round 2).
    #[cfg(unix)]
    #[test]
    fn private_payload_file_delivers_whole_payloads_without_a_name() {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::MetadataExt;
        // SAFETY: plain syscall without arguments.
        if unsafe { libc::geteuid() } == 0 {
            return; // root may open anything
        }
        let open = |name: &std::ffi::CStr, flags: libc::c_int| {
            let mode: libc::c_uint = 0o600;
            // SAFETY: a valid C string; a descriptor returned is closed at once.
            let fd = unsafe { libc::shm_open(name.as_ptr(), flags, mode) };
            if fd >= 0 {
                // SAFETY: closes the descriptor just opened.
                unsafe { libc::close(fd) };
                return Ok(());
            }
            Err(std::io::Error::last_os_error().raw_os_error())
        };
        for size in [10, 16 * 1024, 300 * 1024] {
            let payload: Vec<u8> = (0..size).map(|i| (i % 251) as u8 + 1).collect();
            let mut seen = None;
            let file = private_payload_shm(&payload, |name, _fd| {
                for flags in [libc::O_RDWR, libc::O_RDONLY, libc::O_RDWR | libc::O_CREAT] {
                    assert_eq!(open(name, flags), Err(Some(libc::EACCES)), "{flags:#x}");
                }
                // XNU has no chmod for a shm object, even through its own descriptor (tmpfs on
                // Linux has one, but Linux uses a memfd in production).
                #[cfg(target_os = "macos")]
                {
                    // SAFETY: fchmod on the live descriptor passed in.
                    assert_ne!(
                        unsafe { libc::fchmod(_fd, 0o600) },
                        0,
                        "fchmod changed a shm object"
                    );
                    assert_eq!(open(name, libc::O_RDWR), Err(Some(libc::EACCES)));
                }
                seen = Some(name.to_owned());
            })
            .unwrap();
            let name = seen.expect("the name was offered while it existed");
            assert_eq!(open(&name, libc::O_RDONLY), Err(Some(libc::ENOENT)));
            // SAFETY: reads the flags of a live descriptor.
            let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFD) };
            assert_eq!(flags & libc::FD_CLOEXEC, libc::FD_CLOEXEC);
            assert_eq!(file.metadata().unwrap().mode() & 0o7777, 0);
            let read = mapped(&file);
            assert_eq!(read[..size], payload[..]);
            assert!(read[size..].iter().all(|b| *b == 0));
        }
        assert!(private_payload_file(b"").is_err());
    }

    #[test]
    fn host_runtime_env_keys_match_case_insensitively_and_leave_test_harness_vars() {
        for key in [
            "GOAT2_HOST_TOKEN",
            "GOAT2_DATA_DIR",
            "GOAT2_HOME",
            "goat2_data_dir",
            "GOAT2_HOST_PORT",
            "GOAT2_WEBHOOK_LISTEN_ADDR",
            "goat2_webhook_listen_addr",
            "GOAT2_ARTIFACT_SHARE_LISTEN_ADDR",
            "GOAT2_ARTIFACTS_PUBLISH_ENDPOINT",
            "GOAT2_HOST_OWNER",
            "GOAT2_APP_OWNER_ID",
            "GOAT2_ENGINE_HELPER_ENTRY",
            "GOAT2_FORGE_HELPER_ENTRY",
            "GOAT2_FORGE_HELPER_NODE",
            "GOAT2_FORGE_HELPER_RUN_AS_NODE",
            "GOAT2_SPEECH_ENGINE_DIR",
            "GOAT2_CUA_HELPER",
            "GOAT2_CUA_DRIVER",
            "GOAT_DISCORD_BOT_MENTIONS",
            "T3CODE_PROJECT_ROOT",
            "T3CODE_WORKTREE_PATH",
        ] {
            assert!(is_host_runtime_env_key(key), "{key} must be recognized");
        }
        for allowed in [
            "PATH",
            "HOME",
            "GOAT2_PARITY_FAKE_DIR",
            "GOAT2_FAKE_CODEX_TRANSCRIPT",
            "GOAT2_ACP_PROCESS_TEST_SETTING",
        ] {
            assert!(
                !is_host_runtime_env_key(allowed),
                "{allowed} must not be classified as host runtime"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn scrub_host_runtime_env_strips_inherited_goat2_host_vars_from_child() {
        let mut cmd = std::process::Command::new("/bin/sh");
        cmd.arg("-c").arg(
            "printf '[%s][%s][%s][%s][%s][%s][%s][%s][%s]' \
             \"${GOAT2_DATA_DIR:-}\" \"${GOAT2_HOST_PORT:-}\" \"${GOAT2_HOST_OWNER:-}\" \
             \"${GOAT2_APP_OWNER_ID:-}\" \"${GOAT2_ENGINE_HELPER_ENTRY:-}\" \
             \"${GOAT2_FORGE_HELPER_ENTRY:-}\" \
             \"${ELECTRON_RUN_AS_NODE:-}\" \
             \"${T3CODE_PROJECT_ROOT:-}\" \"${T3CODE_WORKTREE_PATH:-}\"",
        );
        // Simulate an enclosing GOAT 2 session before scrubbing.
        cmd.env("GOAT2_DATA_DIR", "/tmp/live-goat2")
            .env("GOAT2_HOST_PORT", "3874")
            .env("GOAT2_HOST_OWNER", "app")
            .env("GOAT2_APP_OWNER_ID", "live-owner")
            .env("GOAT2_ENGINE_HELPER_ENTRY", "/app/engine.js")
            .env("GOAT2_FORGE_HELPER_ENTRY", "/app/forge.js")
            .env("ELECTRON_RUN_AS_NODE", "1")
            .env("T3CODE_PROJECT_ROOT", "/tmp/other-project")
            .env("T3CODE_WORKTREE_PATH", "/tmp/other-worktree");
        scrub_host_runtime_env(&mut cmd);
        let out = cmd.output().expect("spawn sh");
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout), "[][][][][][][][][]");
    }

    #[tokio::test]
    async fn read_capped_line_handles_crlf_splits_eof_and_resumes_after_too_long() {
        let mut reader = tokio::io::BufReader::with_capacity(4, &b"1234567890\r\nok\n"[..]);
        assert_eq!(
            read_capped_line(&mut reader, 10).await.unwrap(),
            CappedLine::Line("1234567890".to_owned())
        );
        assert_eq!(
            read_capped_line(&mut reader, 10).await.unwrap(),
            CappedLine::Line("ok".to_owned())
        );
        assert_eq!(
            read_capped_line(&mut reader, 10).await.unwrap(),
            CappedLine::Eof
        );

        // Split `\r\n` right at `max_bytes` boundary.
        let mut reader = tokio::io::BufReader::with_capacity(11, &b"1234567890\r\nnext\n"[..]);
        assert_eq!(
            read_capped_line(&mut reader, 10).await.unwrap(),
            CappedLine::Line("1234567890".to_owned())
        );
        assert_eq!(
            read_capped_line(&mut reader, 10).await.unwrap(),
            CappedLine::Line("next".to_owned())
        );

        // Oversized line whose `\n` is inside the first buffer chunk: `discard_until_newline`
        // consumes only the oversized line and leaves the next line intact.
        let mut reader = tokio::io::BufReader::with_capacity(64, &b"12345678901\nafter\n"[..]);
        assert_eq!(
            read_capped_line(&mut reader, 10).await.unwrap(),
            CappedLine::TooLong
        );
        discard_until_newline(&mut reader).await.unwrap();
        assert_eq!(
            read_capped_line(&mut reader, 10).await.unwrap(),
            CappedLine::Line("after".to_owned())
        );

        // Huge oversized line spanning many buffer fills + resumption on the next line.
        let mut input = vec![b'x'; 256 * 1024];
        input.push(b'\n');
        input.extend_from_slice(b"https://accounts.x.ai/device?user_code=ABCD-1234\r\n");
        let mut reader = tokio::io::BufReader::with_capacity(4096, input.as_slice());
        assert_eq!(
            read_capped_line(&mut reader, 4096).await.unwrap(),
            CappedLine::TooLong
        );
        discard_until_newline(&mut reader).await.unwrap();
        assert_eq!(
            read_capped_line(&mut reader, 4096).await.unwrap(),
            CappedLine::Line("https://accounts.x.ai/device?user_code=ABCD-1234".to_owned())
        );
        assert_eq!(
            read_capped_line(&mut reader, 4096).await.unwrap(),
            CappedLine::Eof
        );

        // Huge no-newline EOF-terminated stream.
        let huge_no_nl = vec![b'z'; 256 * 1024];
        let mut reader = tokio::io::BufReader::with_capacity(4096, huge_no_nl.as_slice());
        assert_eq!(
            read_capped_line(&mut reader, 4096).await.unwrap(),
            CappedLine::TooLong
        );
        discard_until_newline(&mut reader).await.unwrap();
        assert_eq!(
            read_capped_line(&mut reader, 4096).await.unwrap(),
            CappedLine::Eof
        );
    }

    #[tokio::test]
    async fn drain_to_eof_consumes_entire_stream() {
        let data = vec![b'a'; 32 * 1024];
        let mut cursor = std::io::Cursor::new(data);
        drain_to_eof(&mut cursor).await;
        assert_eq!(cursor.position() as usize, 32 * 1024);
    }
}
