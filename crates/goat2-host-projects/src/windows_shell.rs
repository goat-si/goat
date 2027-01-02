//! Windows shell helpers: Git Bash env-var command transport, Microsoft Store `WindowsApps` stub
//! exclusion, `%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe` resolution, and
//! exit + stdout/stderr EOF settlement with streaming UTF-16LE/UTF-16BE decoding.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Environment variable used to pass long or backslash-containing commands to Git Bash without
/// hitting ~8 KB argv truncation or Windows/MSYS2 argv backslash mangling.
pub const GIT_BASH_CMD_ENV_VAR: &str = "GOAT2_BASH_CMD";

/// Temporary shell variable name stripped from child exports even under `set -a` (`allexport`).
pub const GIT_BASH_TMP_VAR: &str = "__goat2_cmd";

/// Byte length threshold at or above which Git Bash commands switch from `-c <cmd>` argv to
/// environment-variable transport.
pub const GIT_BASH_ENV_TRANSPORT_THRESHOLD: usize = 4_096;

/// Short `-c` trampoline that copies the command from [`GIT_BASH_CMD_ENV_VAR`], immediately unsets
/// the exported environment variable, clears any export attribute on `__goat2_cmd`, and evaluates
/// the command in the current shell.
pub const GIT_BASH_ENV_EVAL_TRAMPOLINE: &str = r#"__goat2_cmd="$GOAT2_BASH_CMD"; unset GOAT2_BASH_CMD; export -n __goat2_cmd 2>/dev/null || true; eval -- "$__goat2_cmd""#;

/// Prepared invocation arguments and optional transport environment variable for Git Bash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitBashInvocation {
    pub args: Vec<String>,
    pub env_var: Option<(&'static str, String)>,
}

/// Returns true when `path` points to a POSIX `bash` / `sh` executable (such as Git Bash).
pub fn is_bash_executable(path: &Path) -> bool {
    let Some(name) = file_name_ascii_lower(path) else {
        return false;
    };
    matches!(name.as_str(), "bash" | "bash.exe" | "sh" | "sh.exe")
}

/// Returns true when `path` points to Windows PowerShell (`powershell.exe` / `pwsh.exe`).
pub fn is_powershell_executable(path: &Path) -> bool {
    let Some(name) = file_name_ascii_lower(path) else {
        return false;
    };
    matches!(
        name.as_str(),
        "powershell" | "powershell.exe" | "pwsh" | "pwsh.exe"
    )
}

/// Returns true when `path` is `cmd.exe`.
pub fn is_cmd_executable(path: &Path) -> bool {
    let Some(name) = file_name_ascii_lower(path) else {
        return false;
    };
    matches!(name.as_str(), "cmd" | "cmd.exe")
}

/// Returns true when `path` is the Microsoft Store WSL App Execution Alias stub
/// (`...\WindowsApps\bash.exe`), which must be skipped during Git Bash discovery.
pub fn is_windows_apps_bash_stub(path: &Path) -> bool {
    let raw = path.to_string_lossy();
    let mut saw_windows_apps = false;
    let mut last_segment = "";
    for segment in raw.split(['\\', '/']).filter(|s| !s.is_empty()) {
        if segment.eq_ignore_ascii_case("windowsapps") {
            saw_windows_apps = true;
        }
        last_segment = segment;
    }
    saw_windows_apps
        && (last_segment.eq_ignore_ascii_case("bash.exe")
            || last_segment.eq_ignore_ascii_case("bash"))
}

/// Returns true when a Git Bash command should be transported via [`GIT_BASH_CMD_ENV_VAR`]
/// instead of argv (long commands approaching ~8 KB, or commands with backslashes/newlines).
pub fn should_use_git_bash_env_transport(command: &str) -> bool {
    command.len() >= GIT_BASH_ENV_TRANSPORT_THRESHOLD
        || command.contains('\\')
        || command.contains('\n')
        || command.contains('\r')
}

/// Build the argv + optional environment variable for running `command` under Git Bash.
pub fn prepare_git_bash_command(command: &str, login: bool) -> io::Result<GitBashInvocation> {
    if command.contains('\0') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "shell command must not contain NUL bytes",
        ));
    }
    let mut args = Vec::with_capacity(3);
    if login {
        args.push("-l".to_owned());
    }
    args.push("-c".to_owned());
    if should_use_git_bash_env_transport(command) {
        args.push(GIT_BASH_ENV_EVAL_TRAMPOLINE.to_owned());
        Ok(GitBashInvocation {
            args,
            env_var: Some((GIT_BASH_CMD_ENV_VAR, command.to_owned())),
        })
    } else {
        args.push(command.to_owned());
        Ok(GitBashInvocation {
            args,
            env_var: None,
        })
    }
}

/// Return prepared args and optional transport env var for invoking `command` under `shell`.
pub fn windows_shell_args_and_env(
    shell: &Path,
    command: &str,
    login: bool,
) -> io::Result<GitBashInvocation> {
    if command.contains('\0') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "shell command must not contain NUL bytes",
        ));
    }
    if is_bash_executable(shell) {
        return prepare_git_bash_command(command, login);
    }
    if is_powershell_executable(shell) {
        return Ok(GitBashInvocation {
            args: vec![
                "-NoProfile".into(),
                "-NonInteractive".into(),
                "-Command".into(),
                command.to_owned(),
            ],
            env_var: None,
        });
    }
    if is_cmd_executable(shell) {
        return Ok(GitBashInvocation {
            args: vec!["/d".into(), "/s".into(), "/c".into(), command.to_owned()],
            env_var: None,
        });
    }
    let mut args = Vec::with_capacity(3);
    if login {
        args.push("-l".into());
    }
    args.push("-c".into());
    args.push(command.to_owned());
    Ok(GitBashInvocation {
        args,
        env_var: None,
    })
}

/// Configure a `std::process::Command` to execute `command` under `shell` on Windows.
///
/// - Git Bash (`bash.exe` / `sh.exe`): uses env-var transport for long or backslash-bearing
///   commands and clears any inherited `GOAT2_BASH_CMD` / `__goat2_cmd`.
/// - PowerShell (`powershell.exe` / `pwsh.exe`): passes `-NoProfile -NonInteractive -Command`.
/// - `cmd.exe`: passes `/d /s /c`.
pub fn apply_windows_shell_invocation(
    cmd: &mut Command,
    shell: &Path,
    command: &str,
    login: bool,
) -> io::Result<()> {
    let inv = windows_shell_args_and_env(shell, command, login)?;
    cmd.args(&inv.args);
    if is_bash_executable(shell) {
        cmd.env_remove(GIT_BASH_TMP_VAR);
        if let Some((key, value)) = inv.env_var {
            cmd.env(key, value);
        } else {
            cmd.env_remove(GIT_BASH_CMD_ENV_VAR);
        }
    }
    Ok(())
}

/// Resolve a requested shell path on Windows into a real executable.
///
/// - POSIX defaults (`/bin/sh`, `/bin/bash`, bare `sh`/`bash`/`bash.exe`) and Microsoft Store
///   `WindowsApps\bash.exe` stubs resolve via [`discover_git_bash`], falling back to
///   [`resolve_windows_powershell`] when Git Bash is unavailable.
/// - Bare `powershell` / `powershell.exe` resolves strictly via [`resolve_windows_powershell`].
/// - Explicit existing paths (e.g., `C:\Program Files\Git\bin\bash.exe`, `pwsh.exe`, `cmd.exe`)
///   are kept as-is.
pub fn resolve_windows_shell(requested: &Path) -> io::Result<PathBuf> {
    let raw = requested.to_string_lossy();
    let trimmed = raw.trim();
    let is_posix_default = matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "" | "/bin/sh" | "/bin/bash" | "/usr/bin/bash" | "sh" | "bash" | "bash.exe" | "sh.exe"
    );
    if is_posix_default || is_windows_apps_bash_stub(requested) {
        if let Some(bash) = discover_git_bash() {
            return Ok(bash);
        }
        return resolve_windows_powershell();
    }
    if trimmed.eq_ignore_ascii_case("powershell") || trimmed.eq_ignore_ascii_case("powershell.exe")
    {
        return resolve_windows_powershell();
    }
    Ok(requested.to_path_buf())
}

/// Discover a real Git Bash (`bash.exe`) installation on Windows, explicitly skipping any
/// Microsoft Store `WindowsApps\bash.exe` alias stub.
pub fn discover_git_bash() -> Option<PathBuf> {
    let path_env = std::env::var_os("PATH").or_else(|| std::env::var_os("Path"));
    let roots = standard_git_install_roots();
    discover_git_bash_with(path_env.as_deref(), &roots, |p| p.is_file())
}

/// Deterministic Git Bash discovery testable on any OS.
///
/// Preference order:
/// 1. `git.exe` sibling (`...\Git\bin\bash.exe` / `...\Git\usr\bin\bash.exe`) or Git Bash
///    directories directly on `PATH` (skipping `WindowsApps\bash.exe`).
/// 2. Standard Git for Windows install roots (`ProgramFiles\Git`, `ProgramFiles(x86)\Git`,
///    `LocalAppData\Programs\Git`).
/// 3. Any other non-`WindowsApps` `bash.exe` on `PATH`.
pub fn discover_git_bash_with<F>(
    path_env: Option<&OsStr>,
    git_install_roots: &[PathBuf],
    is_file: F,
) -> Option<PathBuf>
where
    F: Fn(&Path) -> bool,
{
    let mut fallback_path_bash: Option<PathBuf> = None;

    if let Some(raw_path) = path_env {
        for dir in split_windows_path(raw_path) {
            let direct = join_windows_subpath(&dir, &["bash.exe"]);
            if !is_windows_apps_bash_stub(&direct) && is_file(&direct) {
                if looks_like_git_bash_path(&direct) {
                    return Some(direct);
                }
                if fallback_path_bash.is_none() {
                    fallback_path_bash = Some(direct);
                }
            }
            let git_exe = join_windows_subpath(&dir, &["git.exe"]);
            if is_file(&git_exe)
                && let Some(parent) = windows_parent(&dir)
            {
                for rel in [&["bin", "bash.exe"][..], &["usr", "bin", "bash.exe"][..]] {
                    let candidate = join_windows_subpath(&parent, rel);
                    if !is_windows_apps_bash_stub(&candidate) && is_file(&candidate) {
                        return Some(candidate);
                    }
                }
            }
        }
    }

    for root in git_install_roots {
        for rel in [&["bin", "bash.exe"][..], &["usr", "bin", "bash.exe"][..]] {
            let candidate = join_windows_subpath(root, rel);
            if !is_windows_apps_bash_stub(&candidate) && is_file(&candidate) {
                return Some(candidate);
            }
        }
    }

    fallback_path_bash
}

/// Resolve Windows PowerShell strictly via `%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe`
/// rather than relying on `PATH` (which may contain shims or omit System32).
pub fn resolve_windows_powershell() -> io::Result<PathBuf> {
    let system_root = std::env::var_os("SystemRoot").or_else(|| std::env::var_os("SYSTEMROOT"));
    let windir = std::env::var_os("WINDIR").or_else(|| std::env::var_os("windir"));
    resolve_windows_powershell_with(system_root.as_deref(), windir.as_deref(), |p| p.is_file())
}

/// Deterministic System32 PowerShell resolver testable on any OS.
pub fn resolve_windows_powershell_with<F>(
    system_root: Option<&OsStr>,
    windir: Option<&OsStr>,
    is_file: F,
) -> io::Result<PathBuf>
where
    F: Fn(&Path) -> bool,
{
    let root_str = system_root
        .and_then(non_empty_trimmed)
        .or_else(|| windir.and_then(non_empty_trimmed))
        .unwrap_or_else(|| r"C:\Windows".to_owned());
    let candidate = join_windows_subpath(
        Path::new(&root_str),
        &["System32", "WindowsPowerShell", "v1.0", "powershell.exe"],
    );
    if is_file(&candidate) {
        Ok(candidate)
    } else {
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("Windows PowerShell not found at {}", candidate.display()),
        ))
    }
}

fn non_empty_trimmed(val: &OsStr) -> Option<String> {
    let text = val.to_string_lossy();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn standard_git_install_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for (var, suffix) in [
        ("ProgramFiles", &["Git"][..]),
        ("ProgramFiles(x86)", &["Git"][..]),
        ("LOCALAPPDATA", &["Programs", "Git"][..]),
    ] {
        if let Some(base) = std::env::var_os(var).and_then(|v| non_empty_trimmed(&v)) {
            let candidate = join_windows_subpath(Path::new(&base), suffix);
            if !roots.contains(&candidate) {
                roots.push(candidate);
            }
        }
    }
    for fallback in [r"C:\Program Files\Git", r"C:\Program Files (x86)\Git"] {
        let candidate = PathBuf::from(fallback);
        if !roots.contains(&candidate) {
            roots.push(candidate);
        }
    }
    roots
}

fn file_name_ascii_lower(path: &Path) -> Option<String> {
    let raw = path.to_string_lossy();
    let name = raw
        .rsplit(['\\', '/'])
        .find(|segment| !segment.is_empty())?;
    Some(name.to_ascii_lowercase())
}

fn looks_like_git_bash_path(path: &Path) -> bool {
    let raw = path.to_string_lossy();
    raw.split(['\\', '/'])
        .any(|segment| segment.eq_ignore_ascii_case("git"))
}

fn split_windows_path(raw: &OsStr) -> Vec<PathBuf> {
    let text = raw.to_string_lossy();
    text.split(';')
        .map(|entry| entry.trim().trim_matches('"'))
        .filter(|entry| !entry.is_empty())
        .map(PathBuf::from)
        .collect()
}

fn join_windows_subpath(base: &Path, parts: &[&str]) -> PathBuf {
    let mut out = base.to_string_lossy().into_owned();
    let sep = if out.contains('/') && !out.contains('\\') {
        '/'
    } else {
        '\\'
    };
    while out.ends_with(['\\', '/']) && out.len() > 3 {
        out.pop();
    }
    for part in parts {
        if !out.ends_with(['\\', '/']) {
            out.push(sep);
        }
        out.push_str(part);
    }
    PathBuf::from(out)
}

fn windows_parent(path: &Path) -> Option<PathBuf> {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim_end_matches(['\\', '/']);
    let idx = trimmed.rfind(['\\', '/'])?;
    if idx == 0 {
        return None;
    }
    Some(PathBuf::from(&trimmed[..idx]))
}

/// Settled result of running a Windows shell command to shell exit AND stdout/stderr EOF.
#[cfg(windows)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsShellOutput {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub stdout_encoding: crate::encoding_guard::StreamEncoding,
    pub stderr_encoding: crate::encoding_guard::StreamEncoding,
    pub timed_out: bool,
}

/// Run a Windows shell command inside a kill-on-close [`goat2_engine_api::spawn_guard::ProcessTree`],
/// decoding piped stdout and stderr via [`StreamingOutputDecoder`], and settling only after BOTH
/// the shell exits AND stdout/stderr reach EOF (terminating the entire process tree on timeout
/// or lingering pipe-holding descendants so captured output is never silently discarded).
#[cfg(windows)]
pub async fn run_windows_shell_command(
    shell: &Path,
    command: &str,
    cwd: &Path,
    login: bool,
    extra_env: &[(String, String)],
    timeout: Option<std::time::Duration>,
    exit_drain: std::time::Duration,
) -> io::Result<WindowsShellOutput> {
    use std::process::Stdio;
    use std::sync::{Arc, Mutex};

    use goat2_engine_api::spawn_guard::{NoConsoleWindow, ProcessTree, spawn_locked};
    use tokio::io::AsyncReadExt;

    use crate::encoding_guard::{StreamEncoding, StreamingOutputDecoder};

    let resolved_shell = resolve_windows_shell(shell)?;
    let mut std_cmd = Command::new(&resolved_shell);
    std_cmd.no_console_window();
    goat2_engine_api::process::scrub_host_runtime_env(&mut std_cmd);
    for (k, v) in extra_env {
        std_cmd.env(k, v);
    }
    apply_windows_shell_invocation(&mut std_cmd, &resolved_shell, command, login)?;
    std_cmd
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    goat2_engine_api::node_inspector::remove_inspector_node_options(&mut std_cmd, true);

    let mut cmd = tokio::process::Command::from(std_cmd);
    let (mut child, tree) = ProcessTree::spawn(&mut cmd, |c| spawn_locked(|| c.spawn()))?;

    let stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("child stdout pipe unavailable"))?;
    let stderr_pipe = child
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("child stderr pipe unavailable"))?;

    let out_buf = Arc::new(Mutex::new((String::new(), StreamEncoding::Utf8)));
    let err_buf = Arc::new(Mutex::new((String::new(), StreamEncoding::Utf8)));

    async fn drain_decoded_pipe<R: tokio::io::AsyncRead + Unpin>(
        mut pipe: R,
        slot: Arc<Mutex<(String, StreamEncoding)>>,
    ) -> io::Result<()> {
        let mut decoder = StreamingOutputDecoder::new();
        let mut buf = [0u8; 8192];
        loop {
            match pipe.read(&mut buf).await {
                Ok(0) => break,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
                Ok(n) => {
                    let piece = decoder.push(&buf[..n]);
                    let enc = decoder.detected_encoding().unwrap_or(StreamEncoding::Utf8);
                    let mut guard = slot.lock().unwrap_or_else(|p| p.into_inner());
                    guard.0.push_str(&piece);
                    guard.1 = enc;
                }
            }
        }
        let tail = decoder.finish();
        let enc = decoder.detected_encoding().unwrap_or(StreamEncoding::Utf8);
        let mut guard = slot.lock().unwrap_or_else(|p| p.into_inner());
        guard.0.push_str(&tail);
        guard.1 = enc;
        Ok(())
    }

    let stdout_task = tokio::spawn(drain_decoded_pipe(stdout_pipe, Arc::clone(&out_buf)));
    let stderr_task = tokio::spawn(drain_decoded_pipe(stderr_pipe, Arc::clone(&err_buf)));
    let stdout_abort = stdout_task.abort_handle();
    let stderr_abort = stderr_task.abort_handle();
    let drain_fut = async move {
        let (r1, r2) = tokio::join!(stdout_task, stderr_task);
        r1.map_err(|e| io::Error::other(format!("stdout reader task failed: {e}")))??;
        r2.map_err(|e| io::Error::other(format!("stderr reader task failed: {e}")))??;
        Ok::<(), io::Error>(())
    };
    tokio::pin!(drain_fut);

    let wait_outcome = match timeout {
        Some(limit) => match tokio::time::timeout(limit, child.wait()).await {
            Ok(res) => Some(res?),
            Err(_) => None,
        },
        None => Some(child.wait().await?),
    };

    let settled = match wait_outcome {
        Some(status) => {
            match tokio::time::timeout(exit_drain, &mut drain_fut).await {
                Ok(res) => res?,
                Err(_) => {
                    // A lingering grandchild kept stdout/stderr open after the shell exited:
                    // terminate the job so inherited handles close and drain_fut reaches real EOF.
                    tree.terminate();
                    let final_drain = exit_drain.max(std::time::Duration::from_secs(1));
                    match tokio::time::timeout(final_drain, &mut drain_fut).await {
                        Ok(res) => res?,
                        Err(_) => {
                            stdout_abort.abort();
                            stderr_abort.abort();
                            tree.close();
                            return Err(io::Error::new(
                                io::ErrorKind::TimedOut,
                                "stdout/stderr did not reach EOF after shell exit and tree termination",
                            ));
                        }
                    }
                }
            }
            Some(status)
        }
        None => {
            tree.terminate();
            let _ = child.kill().await;
            let _ = child.wait().await;
            match tokio::time::timeout(exit_drain, &mut drain_fut).await {
                Ok(Ok(())) => {}
                Ok(Err(err)) => {
                    tree.close();
                    return Err(err);
                }
                Err(_) => {
                    stdout_abort.abort();
                    stderr_abort.abort();
                }
            }
            None
        }
    };

    tree.close();
    let (stdout, stdout_encoding) = out_buf.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let (stderr, stderr_encoding) = err_buf.lock().unwrap_or_else(|p| p.into_inner()).clone();

    match settled {
        Some(status) => Ok(WindowsShellOutput {
            exit_code: status.code(),
            stdout,
            stderr,
            stdout_encoding,
            stderr_encoding,
            timed_out: false,
        }),
        None => Ok(WindowsShellOutput {
            exit_code: None,
            stdout,
            stderr,
            stdout_encoding,
            stderr_encoding,
            timed_out: true,
        }),
    }
}

#[cfg(test)]
#[path = "windows_shell_tests.rs"]
mod tests;
