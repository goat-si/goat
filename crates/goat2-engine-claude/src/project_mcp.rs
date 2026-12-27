//! PERF-P0-09 slice 3: project MCP trust for the servers Claude Code loads by itself.
//!
//! Claude Code reads `.mcp.json` in the session folder and every parent folder. Under GOAT's
//! stream-json launch it starts those stdio servers with no prompt (measured on 2.1.337, even with
//! empty project settings), so a cloned repository could run any command at session start. The
//! one flag-tier switch that stops a project server and keeps everything else (the person's own
//! servers and GOAT's `mcp_set_servers` servers, even one with the same name) is
//! `disabledMcpjsonServers` naming it; there is no wildcard. Matrix and probes:
//! docs/design/devlog/2026-12-10-perf-p0-09-project-mcp-trust.md.
//!
//! A project server stays enabled only when the person approved it in a file they own: the
//! Claude home's `settings.json`, the per-workspace record in `.claude.json` (session folder or
//! git root only), an untracked, unlinked `.claude/settings.local.json` in the session folder or
//! its git root (where interactive Claude writes an approval), or the instance's `--settings` launch argument when it is not a file inside the
//! project. A tracked `settings.local.json` and `.claude/settings.json` never approve: whoever
//! wrote the repository wrote them. A
//! `.mcp.json` that cannot be read as a server list fails closed to `--strict-mcp-config`.

use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::Duration;

use goat2_engine_api::spawn_guard::{NoConsoleWindow, ProcessTree, spawn_locked};
use serde_json::{Map, Value};

/// Largest `.mcp.json` read (Claude Code 2.1.337 reads up to 2 MiB); a bigger one fails closed.
pub const MAX_MCP_JSON_BYTES: u64 = 2 << 20;
/// Most project server names disabled one by one; more fail closed.
pub const MAX_PROJECT_SERVERS: usize = 512;
/// Largest Claude home file read for approvals; a bigger one approves nothing.
pub const MAX_APPROVAL_FILE_BYTES: u64 = 64 << 20;

/// What the launch adds so project-configured servers cannot start unapproved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectMcpGate {
    /// No unapproved project server.
    Open,
    /// Add these names to the flag-tier `disabledMcpjsonServers`.
    Disable(Vec<String>),
    /// A `.mcp.json` could not be read as a server list: `--strict-mcp-config`.
    Strict,
}

/// Where Claude Code keeps the person's files for one launch.
#[derive(Debug, Clone)]
pub struct ClaudeHomeFiles {
    /// `<config dir>/settings.json`.
    pub user_settings: PathBuf,
    /// `<CLAUDE_CONFIG_DIR>/.claude.json`, or `~/.claude.json` without one.
    pub state: PathBuf,
}

impl ClaudeHomeFiles {
    /// `config_dir` is `CLAUDE_CONFIG_DIR` when set; otherwise `~/.claude` with the state
    /// file beside it in `home`.
    pub fn resolve(config_dir_env: Option<&Path>, home: Option<&Path>) -> Option<Self> {
        match config_dir_env {
            Some(dir) => Some(Self {
                user_settings: dir.join("settings.json"),
                state: dir.join(".claude.json"),
            }),
            None => home.map(|home| Self {
                user_settings: home.join(".claude").join("settings.json"),
                state: home.join(".claude.json"),
            }),
        }
    }
}

/// Decide the gate for a session in `cwd` (absolute). `launch_settings` is the instance's
/// `--settings` launch argument, or None when it was read from a file inside the project.
pub fn gate(
    cwd: &Path,
    home: Option<&ClaudeHomeFiles>,
    launch_settings: Option<&Map<String, Value>>,
) -> ProjectMcpGate {
    project_gate(
        cwd,
        home_policy(cwd, home, &mut BTreeSet::new()),
        launch_settings,
    )
}

fn home_policy(
    cwd: &Path,
    home: Option<&ClaudeHomeFiles>,
    denied: &mut BTreeSet<String>,
) -> Approvals {
    let mut approved = Approvals::default();
    if let Some(home) = home {
        if let Some(Value::Object(settings)) = read_json(&home.user_settings) {
            collect_disabled(&settings, denied);
            approved.add(&settings);
        }
        if let Some(Value::Object(state)) = read_json(&home.state) {
            collect_disabled(&state, denied);
            for key in project_keys(cwd) {
                if let Some(Value::Object(record)) = state
                    .get("projects")
                    .and_then(|projects| projects.get(&key))
                {
                    collect_disabled(record, denied);
                    approved.add(record);
                }
            }
        }
    }
    approved
}

fn project_gate(
    cwd: &Path,
    mut approved: Approvals,
    launch_settings: Option<&Map<String, Value>>,
) -> ProjectMcpGate {
    let mut names = BTreeSet::new();
    let mut disabled = BTreeSet::new();
    for dir in cwd.ancestors() {
        match servers_in(&dir.join(".mcp.json"), &mut disabled) {
            Ok(found) => names.extend(found),
            Err(()) => return ProjectMcpGate::Strict,
        }
        if names.len() > MAX_PROJECT_SERVERS {
            return ProjectMcpGate::Strict;
        }
    }
    if names.is_empty() {
        return ProjectMcpGate::Open;
    }
    // A person approves a name, and an agent behind a Vault fence can change what it starts.
    if crate::fence::is_on() {
        return ProjectMcpGate::Disable(names.into_iter().collect());
    }
    if let Some(settings) = launch_settings {
        approved.add(settings);
    }
    // Interactive Claude writes a "use this project's server" answer to the gitignored
    // `settings.local.json` in the session folder or, for a subfolder, the git root. One the
    // repository ships (tracked, or reached through a link it committed) is the repository's word.
    if !approved.all {
        for dir in local_settings_dirs(cwd) {
            if let Some(settings) = untracked_local_settings(&dir) {
                approved.add(&settings);
            }
        }
    }
    let blocked: Vec<String> = names
        .into_iter()
        .filter(|name| disabled.contains(name) || !(approved.all || approved.names.contains(name)))
        .collect();
    if blocked.is_empty() {
        ProjectMcpGate::Open
    } else {
        ProjectMcpGate::Disable(blocked)
    }
}

/// The folders whose files the project owns: the session folder and its git root (the nearest
/// folder holding `.git`), as given and resolved through links.
pub fn project_roots(cwd: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let resolved = std::fs::canonicalize(cwd).ok();
    for base in std::iter::once(cwd).chain(resolved.as_deref()) {
        let git_root = base.ancestors().find(|dir| dir.join(".git").exists());
        for root in std::iter::once(base).chain(git_root) {
            if !roots.iter().any(|r: &PathBuf| r == root) {
                roots.push(root.to_path_buf());
            }
        }
    }
    roots
}

/// Whether `path` (resolved through links) lies inside the project of `cwd`.
pub fn inside_project(cwd: &Path, path: &Path) -> bool {
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    project_roots(cwd).iter().any(|root| path.starts_with(root))
}

/// Apply the gate to the flag-tier settings and the passthrough arguments.
pub fn apply(
    gate: ProjectMcpGate,
    settings: &mut Map<String, Value>,
    passthrough: &mut Vec<String>,
) {
    match gate {
        ProjectMcpGate::Open => {}
        ProjectMcpGate::Disable(names) => {
            let mut list = match settings.remove("disabledMcpjsonServers") {
                Some(Value::Array(list)) => list,
                _ => Vec::new(),
            };
            for name in names {
                if !list.iter().any(|v| v.as_str() == Some(name.as_str())) {
                    list.push(Value::String(name));
                }
            }
            settings.insert("disabledMcpjsonServers".into(), Value::Array(list));
        }
        ProjectMcpGate::Strict => {
            let has_mcp_config = passthrough
                .iter()
                .any(|a| a == "--mcp-config" || a.starts_with("--mcp-config="));
            if !has_mcp_config {
                passthrough.push("--mcp-config".into());
                passthrough.push(crate::launch::EMPTY_MCP_CONFIG_JSON.into());
            }
            if !passthrough.iter().any(|a| a == "--strict-mcp-config") {
                passthrough.push("--strict-mcp-config".into());
            }
        }
    }
}

#[derive(Default)]
struct Approvals {
    all: bool,
    names: BTreeSet<String>,
}

impl Approvals {
    fn add(&mut self, settings: &Map<String, Value>) {
        if settings.get("enableAllProjectMcpServers") == Some(&Value::Bool(true)) {
            self.all = true;
        }
        if let Some(Value::Array(list)) = settings.get("enabledMcpjsonServers") {
            self.names
                .extend(list.iter().filter_map(Value::as_str).map(str::to_owned));
        }
    }
}

/// The `.claude.json` project keys that hold the person's approval for `cwd`: Claude keeps
/// its record per workspace, so only the session folder and its git root count, never a parent
/// whose approved name a nested repository could reuse.
fn project_keys(cwd: &Path) -> Vec<String> {
    project_roots(cwd)
        .into_iter()
        .map(|root| root.to_string_lossy().into_owned())
        .collect()
}

/// The session folder and its git root (as given, never through links).
fn local_settings_dirs(cwd: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![cwd.to_path_buf()];
    if let Some(root) = cwd.ancestors().find(|dir| dir.join(".git").exists())
        && root != cwd
    {
        dirs.push(root.to_path_buf());
    }
    dirs
}

/// `<dir>/.claude/settings.local.json` when neither it nor `.claude` is a link, it is a
/// regular file, and git says it does not track it.
fn untracked_local_settings(dir: &Path) -> Option<Map<String, Value>> {
    let claude = dir.join(".claude");
    let local = claude.join("settings.local.json");
    let claude_meta = std::fs::symlink_metadata(&claude).ok()?;
    let local_meta = std::fs::symlink_metadata(&local).ok()?;
    if !claude_meta.is_dir() || !local_meta.is_file() {
        return None;
    }
    if !git_says_untracked(dir, Path::new(".claude/settings.local.json")) {
        return None;
    }
    match read_json(&local)? {
        Value::Object(settings) => Some(settings),
        _ => None,
    }
}

/// `git ls-files` exits 1 for a path it does not track. Anything else (tracked, no git, not a
/// repository, git missing, no answer within [GIT_CHECK_TIMEOUT]) counts as tracked. `path` is
/// relative to `dir` and matched literally.
fn git_says_untracked(dir: &Path, path: &Path) -> bool {
    use goat2_engine_api::vault_fence::{FenceScope, FencedCommand, program};
    // Behind the Vault fence like every git of GOAT, because a repository can make git run something.
    let scope = FenceScope::Work {
        folder: dir,
        private_folders: &[],
    };
    let Ok(found) = program::find("git", None, Some(scope)) else {
        return false;
    };
    let mut fenced = (found.fence).map(|request| FencedCommand::discarded(request, &found.path));
    let mut plain = std::process::Command::new(&found.path);
    plain.no_console_window();
    let command = match &mut fenced {
        Some(fenced) => fenced.as_std_mut(),
        None => &mut plain,
    };
    command
        .no_console_window()
        // Never a repository laid out in the folder itself: a sandboxed program can make one, and
        // its config runs commands.
        .args(["-c", "safe.bareRepository=explicit"])
        .arg("-C")
        .arg(dir)
        .args(["ls-files", "--error-unmatch", "--"])
        .arg(path)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_GLOB_PATHSPECS")
        .env_remove("GIT_ICASE_PATHSPECS")
        .env("GIT_LITERAL_PATHSPECS", "1");
    let started = match fenced {
        // The launcher made a session for it. There is no fence on Windows, so its tree is empty.
        Some(fenced) => fenced
            .spawn_std()
            .and_then(goat2_engine_api::vault_fence::StartingStdChild::confirm_blocking)
            .map(|child| (child, ProcessTree::default())),
        None => {
            plain
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            start(&mut plain)
        }
    };
    started.is_ok_and(|(child, tree)| exit_code_within(child, &tree, GIT_CHECK_TIMEOUT) == Some(1))
}

/// Git with everything it starts: on Windows git on PATH is a wrapper around the real one.
fn start(command: &mut Command) -> std::io::Result<(Child, ProcessTree)> {
    ProcessTree::spawn_std(command, |command| spawn_locked(|| command.spawn()))
}

/// The code `child` exits with within `limit`. On Windows nothing it started runs on, whichever way it ends.
fn exit_code_within(mut child: Child, tree: &ProcessTree, limit: Duration) -> Option<i32> {
    let deadline = std::time::Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                tree.close();
                return status.code();
            }
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            _ => {
                tree.close();
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// How long a launch waits for the `settings.local.json` tracking check.
const GIT_CHECK_TIMEOUT: Duration = Duration::from_secs(2);

/// The server names one `.mcp.json` declares. Missing or a directory: none. Special files
/// (FIFOs, named pipes, sockets, devices) and anything Claude might still read that GOAT cannot
/// read as a list of names fail closed (`Err`) without ever blocking.
fn servers_in(path: &Path, disabled: &mut BTreeSet<String>) -> Result<Vec<String>, ()> {
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(Vec::new());
        }
        Err(_) => return Err(()),
    };
    if meta.is_dir() {
        return Ok(Vec::new());
    }
    if !meta.is_file() {
        return Err(());
    }
    let text = read_capped(path, MAX_MCP_JSON_BYTES).ok_or(())?;
    let value: Value = serde_json::from_str(&text).map_err(|_| ())?;
    let Value::Object(top) = value else {
        return Err(());
    };
    match top.get("mcpServers") {
        None => Ok(Vec::new()),
        Some(Value::Object(servers)) => {
            collect_disabled(&top, disabled);
            Ok(servers.keys().cloned().collect())
        }
        Some(_) => Err(()),
    }
}

fn collect_disabled(config: &Map<String, Value>, disabled: &mut BTreeSet<String>) {
    let Some(Value::Object(servers)) = config.get("mcpServers") else {
        return;
    };
    for (name, entry) in servers {
        if entry.get("disabled").is_some_and(|v| v != false)
            || entry.get("enabled") == Some(&Value::Bool(false))
        {
            disabled.insert(name.clone());
        }
    }
}

/// Claude ignores disabled on user and explicitly imported servers. Its project-only
/// disabledMcpjsonServers list does not cover them. Preserve existing deny rules.
pub(crate) fn gate_for_launch(
    cwd: &Path,
    home: Option<&ClaudeHomeFiles>,
    launch_settings: Option<&Map<String, Value>>,
    settings: &mut Map<String, Value>,
    args: &[String],
) -> ProjectMcpGate {
    let mut disabled = BTreeSet::new();
    let approved = home_policy(cwd, home, &mut disabled);
    let gate = project_gate(cwd, approved, launch_settings);
    // --mcp-config takes one or more JSON documents or paths, and may repeat.
    let mut importing = false;
    for arg in args {
        let raw = if let Some(value) = arg.strip_prefix("--mcp-config=") {
            importing = true;
            value
        } else if arg.starts_with('-') {
            importing = arg == "--mcp-config";
            continue;
        } else if importing {
            arg.as_str()
        } else {
            continue;
        };
        let config = if raw.trim_start().starts_with('{') {
            serde_json::from_str(raw).ok()
        } else {
            read_json(&cwd.join(raw))
        };
        if let Some(Value::Object(config)) = config {
            collect_disabled(&config, &mut disabled);
        }
    }
    if disabled.is_empty() {
        return gate;
    }
    let mut rules = match settings.remove("deniedMcpServers") {
        Some(Value::Array(rules)) => rules,
        _ => Vec::new(),
    };
    rules.extend(
        disabled
            .into_iter()
            .map(|name| serde_json::json!({"serverName":name})),
    );
    settings.insert("deniedMcpServers".into(), Value::Array(rules));
    gate
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&read_capped(path, MAX_APPROVAL_FILE_BYTES)?).ok()
}

/// Opens `path` without blocking on FIFOs/named pipes and verifies via `fstat` on the opened file
/// descriptor that it is strictly a regular file (eliminating TOCTOU races with special files).
#[cfg(unix)]
fn open_regular_nonblocking(path: &Path) -> Option<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    if !file.metadata().ok()?.file_type().is_file() {
        return None;
    }
    Some(file)
}

#[cfg(windows)]
fn is_windows_device_or_pipe_path(path: &Path) -> bool {
    let raw = path.to_string_lossy();
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with(r"\\.\")
        || lower.starts_with(r"\\?\pipe\")
        || lower.starts_with("//./")
        || lower.starts_with("//?/pipe/")
    {
        return true;
    }
    path.file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|stem| {
            matches!(
                stem.to_ascii_uppercase().as_str(),
                "CON"
                    | "PRN"
                    | "AUX"
                    | "NUL"
                    | "COM1"
                    | "COM2"
                    | "COM3"
                    | "COM4"
                    | "COM5"
                    | "COM6"
                    | "COM7"
                    | "COM8"
                    | "COM9"
                    | "LPT1"
                    | "LPT2"
                    | "LPT3"
                    | "LPT4"
                    | "LPT5"
                    | "LPT6"
                    | "LPT7"
                    | "LPT8"
                    | "LPT9"
            )
        })
}

/// Opens `path` on Windows without following reparse points into named pipes or devices:
/// - Rejects device/pipe prefixes (`\\.\`, `\\?\pipe\`) and reserved DOS device stems.
/// - Opens with `FILE_FLAG_OPEN_REPARSE_POINT | SECURITY_SQOS_PRESENT` (anonymous SQOS, never
///   impersonates a pipe server and never traverses a swapped reparse point implicitly).
/// - Follows regular symlinks explicitly with bounded depth (<= 8), re-checking each target.
/// - Verifies the final opened handle via `file.metadata()` (`GetFileInformationByHandle`, which
///   fails closed on `FILE_TYPE_PIPE`/`FILE_TYPE_CHAR`) before any `ReadFile` call.
#[cfg(windows)]
fn open_regular_nonblocking(path: &Path) -> Option<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const SECURITY_SQOS_PRESENT: u32 = 0x0010_0000;
    const MAX_SYMLINK_HOPS: usize = 8;

    let mut current = path.to_path_buf();
    for _ in 0..=MAX_SYMLINK_HOPS {
        if is_windows_device_or_pipe_path(&current) {
            return None;
        }
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | SECURITY_SQOS_PRESENT)
            .open(&current)
            .ok()?;
        let meta = file.metadata().ok()?;
        let ft = meta.file_type();
        if ft.is_symlink() {
            let target = std::fs::read_link(&current).ok()?;
            current = if target.is_absolute() {
                target
            } else {
                current.parent()?.join(target)
            };
            continue;
        }
        return ft.is_file().then_some(file);
    }
    None
}

#[cfg(not(any(unix, windows)))]
fn open_regular_nonblocking(_path: &Path) -> Option<std::fs::File> {
    None
}

/// Reads up to `cap` UTF-8 bytes from a regular file without blocking on FIFOs/special files.
pub(crate) fn read_regular_file_capped(path: &Path, cap: u64) -> Option<String> {
    read_capped(path, cap)
}

/// Validates a single `--mcp-config` argument (inline JSON object or file path) without blocking
/// on FIFOs/special files, returning an inline JSON string so the spawned Claude CLI never
/// re-opens a filesystem path (eliminating stat-then-spawn TOCTOU races).
pub(crate) fn snapshot_mcp_config_arg(cwd: &str, raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("The --mcp-config launch argument is empty. Fix it in the Claude launch arguments, then send the message again.".to_string());
    }
    if trimmed.starts_with('{') {
        return match serde_json::from_str::<Value>(trimmed) {
            Ok(Value::Object(_)) => Ok(trimmed.to_string()),
            _ => Err("Claude could not parse the inline --mcp-config launch argument as a JSON object. Fix it in the Claude launch arguments, then send the message again.".to_string()),
        };
    }
    let resolved = crate::launch::parse::resolve_path(cwd, trimmed);
    let parsed = read_regular_file_capped(&resolved, MAX_APPROVAL_FILE_BYTES)
        .and_then(|text| serde_json::from_str::<Value>(&text).ok());
    match parsed {
        Some(val @ Value::Object(_)) => serde_json::to_string(&val).map_err(|_| {
            "Claude could not serialize the --mcp-config launch argument.".to_string()
        }),
        _ => Err(format!(
            "Claude could not read the --mcp-config launch argument at {} as a regular JSON object file. Fix the path in the Claude launch arguments, then send the message again.",
            resolved.display()
        )),
    }
}

fn read_capped(path: &Path, cap: u64) -> Option<String> {
    let file = open_regular_nonblocking(path)?;
    if file.metadata().ok()?.len() > cap {
        return None;
    }
    let mut text = String::new();
    file.take(cap + 1).read_to_string(&mut text).ok()?;
    (text.len() as u64 <= cap).then_some(text)
}

#[cfg(all(test, windows))]
#[path = "project_mcp_windows_tests.rs"]
mod windows_tests;

#[cfg(all(test, unix))]
mod planted_repository_tests {
    use super::*;
    /// A folder a sandboxed program turned into a repository without `.git`: its config runs a command that
    /// leaves `ran` behind.
    #[cfg(unix)]
    fn planted_repository() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}: {out:?}");
        };
        git(&["init", "-q", "--bare", "."]);
        for (key, value) in [
            ("core.bare", "false"),
            ("core.worktree", "."),
            ("core.fsmonitor", "touch ran; false"),
            (
                "remote.origin.url",
                "https://gitlab.example.test/team/repo.git",
            ),
        ] {
            git(&["--git-dir=.", "config", key, value]);
        }
        std::fs::write(dir.path().join("tracked"), "x").unwrap();
        git(&[
            "--git-dir=.",
            "-c",
            "core.fsmonitor=false",
            "add",
            "tracked",
        ]);
        assert!(!dir.path().join("ran").exists());
        dir
    }

    #[test]
    fn the_settings_check_refuses_a_planted_repository() {
        let dir = planted_repository();
        // Counted as tracked, so the settings are not used.
        assert!(!git_says_untracked(dir.path(), Path::new("other")));
        assert!(!dir.path().join("ran").exists(), "the planted command ran");
    }
}
