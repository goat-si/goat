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

/// The Node shipped beside the host in a server install for its helpers: `<dir>/node/bin/node`
/// (Windows `<dir>\node\node.exe`). A headless machine may have no Node of its own.
pub fn bundled_node(dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let node = if cfg!(windows) {
        dir.join("node").join("node.exe")
    } else {
        dir.join("node").join("bin").join("node")
    };
    node.is_file().then_some(node)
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
    // goat2_server_full_archive: the helpers and Node a server install ships are found beside the host.
    #[test]
    fn helpers_and_node_beside_the_host_are_found_only_when_present() {
        let dir = std::env::temp_dir().join(format!("goat2-bundled-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(super::bundled_helper_entry(&dir, "forge-helper"), None);
        assert_eq!(super::bundled_node(&dir), None);
        let entry = dir.join("forge-helper").join("dist").join("main.js");
        std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
        std::fs::write(&entry, b"// helper").unwrap();
        let node = if cfg!(windows) {
            dir.join("node").join("node.exe")
        } else {
            dir.join("node").join("bin").join("node")
        };
        std::fs::create_dir_all(node.parent().unwrap()).unwrap();
        std::fs::write(&node, b"node").unwrap();
        assert_eq!(
            super::bundled_helper_entry(&dir, "forge-helper"),
            Some(entry)
        );
        assert_eq!(super::bundled_helper_entry(&dir, "engine-helper"), None);
        assert_eq!(super::bundled_node(&dir), Some(node));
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
