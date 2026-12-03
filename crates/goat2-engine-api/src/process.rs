//! Shared child-process utilities: bounded front-trimming stderr tails and process-group guards.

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
    "GOAT2_HOST_PORT",
    "GOAT2_HOST_OWNER",
    "GOAT2_APP_OWNER_ID",
    "GOAT2_SERVICE_UNIT",
    "GOAT2_SHELL_ENV",
    "GOAT2_ENGINE_HELPER_ENTRY",
    "GOAT2_ENGINE_HELPER_NODE",
    "GOAT2_ENGINE_HELPER_RUN_AS_NODE",
    "GOAT2_FORGE_HELPER_ENTRY",
    "GOAT2_FORGE_HELPER_NODE",
    "GOAT2_FORGE_HELPER_RUN_AS_NODE",
    "GOAT2_CUA_HELPER",
    "GOAT2_CUA_DRIVER",
];

/// Returns `true` when `name` matches one of [HOST_RUNTIME_ENV_KEYS] (ASCII case-insensitive).
pub fn is_host_runtime_env_key(name: &str) -> bool {
    HOST_RUNTIME_ENV_KEYS
        .iter()
        .any(|key| key.eq_ignore_ascii_case(name))
}

/// Removes [HOST_RUNTIME_ENV_KEYS] and `ELECTRON_RUN_AS_NODE` from `command` (including any
/// case-variant keys currently present in this process's environment).
pub fn scrub_host_runtime_env(command: &mut std::process::Command) {
    for key in HOST_RUNTIME_ENV_KEYS {
        command.env_remove(key);
    }
    command.env_remove("ELECTRON_RUN_AS_NODE");
    for (name, _) in std::env::vars_os() {
        let text = name.to_string_lossy();
        if is_host_runtime_env_key(&text) || text.eq_ignore_ascii_case("ELECTRON_RUN_AS_NODE") {
            command.env_remove(&name);
        }
    }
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
/// (clamped to -20..=19), from the host right after the spawn.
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
        let target = (current + nice).clamp(-20, 19);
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

/// A copy of `fd` that children inherit, numbered 3 or above, to hand to a child of ours by
/// number (`--policy-fd <n>`, `--overlay-fd <n>`) instead of moving it with dup2 in a
/// `pre_exec` hook (see [lower_spawned_priority] for why there is none).
///
/// The copy is created without `FD_CLOEXEC`, so every child the host starts on any thread while
/// it is open inherits it as well: keep it only until the spawn returns, then drop it. Each caller
/// says why such a stray copy is harmless for its descriptor.
#[cfg(unix)]
pub fn inheritable_copy(fd: std::os::fd::BorrowedFd<'_>) -> std::io::Result<std::os::fd::OwnedFd> {
    use std::os::fd::{AsRawFd, FromRawFd};
    // SAFETY: F_DUPFD duplicates a live descriptor into a new one that only this function owns.
    let copy = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD, 3) };
    if copy < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `copy` is a fresh descriptor owned by nobody else.
    Ok(unsafe { std::os::fd::OwnedFd::from_raw_fd(copy) })
}

/// A file holding `payload` that never has a name and that nobody can change, for handing data to a
/// child with [inheritable_copy], where a host child started on another thread may inherit the copy
/// too. Linux: a memfd at offset 0, sealed against writes, resizing and further seals, so even a
/// reopen through `/proc/<pid>/fd` cannot write. Elsewhere: the read end of a pipe whose write end
/// only this process ever holds (CLOEXEC, closed once the payload is written), so a stray holder can
/// at most consume bytes, and a reader then gets a truncated document and fails. Readers should read
/// at explicit offsets where they can (the memfd offset is shared with every copy).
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
        pipe_payload(payload)
    }
}

/// [sealed_payload_file] off Linux: the read end of a pipe holding `payload`. Up to 16 KiB (the
/// smallest pipe buffer, macOS) is written here; a larger payload is written by a thread that ends
/// when the reader has taken it all or is gone (EPIPE).
#[cfg(all(unix, any(not(target_os = "linux"), test)))]
fn pipe_payload(payload: &[u8]) -> std::io::Result<std::fs::File> {
    use std::io::Write;
    let (reader, mut writer) = std::io::pipe()?;
    if payload.len() <= 16 * 1024 {
        writer.write_all(payload)?;
    } else {
        let payload = payload.to_vec();
        std::thread::Builder::new()
            .name("goat2-payload".into())
            .spawn(move || {
                let _ = writer.write_all(&payload);
            })?;
    }
    Ok(std::fs::File::from(std::os::fd::OwnedFd::from(reader)))
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios"))))]
unsafe fn errno_location() -> *mut libc::c_int {
    unsafe { libc::__errno_location() }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// A holder of the handed-over file (or of an inheritable copy) reads the payload but cannot
    /// write, resize, or (Linux) reopen it writable through /proc.
    #[cfg(unix)]
    #[test]
    fn sealed_payload_file_reads_back_and_refuses_changes() {
        use std::io::{Read, Write};
        use std::os::fd::{AsFd, AsRawFd};
        let file = sealed_payload_file(b"{\"policy\":1}").unwrap();
        let mut copy = std::fs::File::from(inheritable_copy(file.as_fd()).unwrap());
        assert!(copy.as_raw_fd() >= 3);
        assert!(copy.write(b"x").is_err());
        assert!(copy.set_len(0).is_err());
        #[cfg(target_os = "linux")]
        if let Ok(mut reopened) = std::fs::OpenOptions::new()
            .write(true)
            .open(format!("/proc/self/fd/{}", copy.as_raw_fd()))
        {
            assert!(reopened.write(b"x").is_err());
        }
        let mut text = String::new();
        copy.read_to_string(&mut text).unwrap();
        assert_eq!(text, "{\"policy\":1}");
    }

    /// The pipe form (macOS): small and large payloads arrive whole and the reader holds no name or
    /// write access.
    #[cfg(unix)]
    #[test]
    fn pipe_payload_delivers_whole_payloads_read_only() {
        use std::io::{Read, Write};
        use std::os::unix::fs::FileTypeExt;
        for size in [10, 16 * 1024, 200 * 1024] {
            let payload: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
            let mut file = pipe_payload(&payload).unwrap();
            assert!(file.metadata().unwrap().file_type().is_fifo());
            assert!(file.write(b"x").is_err());
            let mut read = Vec::new();
            file.read_to_end(&mut read).unwrap();
            assert_eq!(read, payload);
        }
    }

    #[test]
    fn host_runtime_env_keys_match_case_insensitively_and_leave_test_harness_vars() {
        for key in [
            "GOAT2_HOST_TOKEN",
            "GOAT2_DATA_DIR",
            "goat2_data_dir",
            "GOAT2_HOST_PORT",
            "GOAT2_HOST_OWNER",
            "GOAT2_APP_OWNER_ID",
            "GOAT2_ENGINE_HELPER_ENTRY",
            "GOAT2_FORGE_HELPER_ENTRY",
            "GOAT2_FORGE_HELPER_NODE",
            "GOAT2_FORGE_HELPER_RUN_AS_NODE",
            "GOAT2_CUA_HELPER",
            "GOAT2_CUA_DRIVER",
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
            "printf '[%s][%s][%s][%s][%s][%s][%s]' \
             \"${GOAT2_DATA_DIR:-}\" \"${GOAT2_HOST_PORT:-}\" \"${GOAT2_HOST_OWNER:-}\" \
             \"${GOAT2_APP_OWNER_ID:-}\" \"${GOAT2_ENGINE_HELPER_ENTRY:-}\" \
             \"${GOAT2_FORGE_HELPER_ENTRY:-}\" \"${ELECTRON_RUN_AS_NODE:-}\"",
        );
        // Simulate an enclosing GOAT 2 session before scrubbing.
        cmd.env("GOAT2_DATA_DIR", "/tmp/live-goat2")
            .env("GOAT2_HOST_PORT", "3874")
            .env("GOAT2_HOST_OWNER", "app")
            .env("GOAT2_APP_OWNER_ID", "live-owner")
            .env("GOAT2_ENGINE_HELPER_ENTRY", "/app/engine.js")
            .env("GOAT2_FORGE_HELPER_ENTRY", "/app/forge.js")
            .env("ELECTRON_RUN_AS_NODE", "1");
        scrub_host_runtime_env(&mut cmd);
        let out = cmd.output().expect("spawn sh");
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout), "[][][][][][][]");
    }
}
