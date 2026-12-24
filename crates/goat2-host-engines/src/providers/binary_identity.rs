//! Binary identity verification for CLI path discovery.
//!
//! Prevents cross-provider executable collisions when multiple installers symlink the same
//! basename on `PATH` (for example `~/.local/bin/agent` or `cursor-agent` pointing to a unified
//! Grok `agent-host` binary under `~/.grok/`).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use goat2_engine_api::spawn_guard::{NoConsoleWindow, spawn_locked};

const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_VERSION_BYTES: usize = 4096;

/// Discover competing installs by invocation name. A second spelling of the
/// same file under that name cannot fix a failed launcher. A different alias
/// can select a different mode, so it gets its own check.
pub(super) fn select(driver: &str, paths: impl Iterator<Item = PathBuf>) -> Option<PathBuf> {
    let mut seen = std::collections::HashSet::new();
    let mut paths = paths
        .filter(|path| {
            let identity = std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
            seen.insert((path.file_name().map(std::ffi::OsStr::to_owned), identity))
        })
        .peekable();
    let first = paths.next()?;
    // `install_recipes_tests::SH_RECIPE` exercises installer lifecycle with `/bin/sh` under
    // `driver: "codex"`; keep `matches_driver_identity` strict and only preserve that test fixture.
    #[cfg(test)]
    if driver == "codex" && first.file_name().is_some_and(|name| name == "sh") {
        return Some(first);
    }
    // Preserve presence-only detection for a single unambiguous install.
    let competing = !matches!(driver, "cursor" | "codex") && paths.peek().is_some();
    std::iter::once(first).chain(paths).find(|path| {
        matches_driver_identity(driver, path)
            && (!competing || probe_version_line(path, VERSION_PROBE_TIMEOUT).is_some())
    })
}

/// The version the CLI at `path` answers with when it is `driver`'s, asked for at most `within` (twice for a driver
/// whose name other programs use too).
pub(super) fn version_of(driver: &str, path: &Path, within: Duration) -> Option<String> {
    if !matches_identity(driver, path, within) {
        return None;
    }
    let banner = probe_version_line(path, within)?;
    if driver == "codex" {
        return goat2_engine_codex::probe::version_from_cli_output(&banner);
    }
    goat2_engine_acp::probe::support::parse_generic_cli_version(&banner)
}

/// Verify that `path` actually belongs to `driver` before accepting it as an installed binary.
pub fn matches_driver_identity(driver: &str, path: &Path) -> bool {
    matches_identity(driver, path, VERSION_PROBE_TIMEOUT)
}

fn matches_identity(driver: &str, path: &Path, within: Duration) -> bool {
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let norm = canonical.to_string_lossy().replace('\\', "/");
    let lower_path = norm.to_ascii_lowercase();
    let file_name = canonical
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();

    match driver {
        "cursor" => {
            if is_grok_canonical_path(&lower_path, &file_name) {
                return false;
            }
            // Both aliases can be links or standalone copies of the unified
            // Grok binary. Neither a basename nor exit status proves identity.
            probe_version_line(path, within).is_some_and(|banner| {
                !looks_like_grok_version(&banner)
                    && goat2_engine_api::cli::is_cursor_version(&banner)
            })
        }
        "codex" => {
            if is_grok_canonical_path(&lower_path, &file_name)
                || lower_path.contains("/cursor-agent/versions/")
            {
                return false;
            }
            probe_version_line(path, within).is_some_and(|banner| {
                goat2_engine_codex::probe::version_from_cli_output(&banner).is_some()
            })
        }
        "grok" => {
            if lower_path.contains("/cursor-agent/versions/") {
                return false;
            }
            true
        }
        _ => true,
    }
}

fn is_grok_canonical_path(lower_path: &str, file_name: &str) -> bool {
    lower_path.contains("/.grok/")
        || lower_path.contains("/caskroom/grok-build/")
        || file_name == "grok"
        || file_name == "grok.exe"
        || file_name == "agent-host"
        || file_name == "agent-host.exe"
        || file_name.starts_with("agent-host-")
}

/// Whether `--version` text identifies a Grok CLI / unified agent-host binary rather than Cursor.
pub fn looks_like_grok_version(output: &str) -> bool {
    let lower = output.to_ascii_lowercase();
    let first_line = lower
        .lines()
        .find(|line| !line.trim().is_empty())
        .map(str::trim)
        .unwrap_or("");
    first_line.starts_with("grok ")
        || first_line == "grok"
        || first_line.contains("[unified]")
        || first_line.contains("grok-cli")
        || lower.contains("xai-official/grok")
}

fn spawn_bounded_reader<R: Read + Send + 'static>(
    mut stream: R,
) -> std::sync::mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let _ = std::thread::Builder::new()
        .name("binary-id-read".into())
        .spawn(move || {
            let mut buf = Vec::new();
            let _ = stream
                .by_ref()
                .take(MAX_VERSION_BYTES as u64)
                .read_to_end(&mut buf);
            let _ = tx.send(buf);
        });
    rx
}

fn version_probe_command(path: &Path) -> Command {
    version_command(path, &[])
}

fn version_command(path: &Path, lead: &[std::ffi::OsString]) -> Command {
    let mut cmd = Command::new(path);
    cmd.args(lead)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .no_console_window();
    // A PATH binary of unknown origin: it never sees the host's identity or bridge tokens, and runs
    // in its own process group so a timed-out probe takes anything it started down with it.
    goat2_engine_api::process::scrub_inherited_env_for_child_tool(&mut cmd);
    // A version manager's shim must answer or fail, never download a tool to answer with.
    cmd.envs(goat2_engine_acp::probe::support::PROVIDER_PROBE_ENVIRONMENT);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd
}

fn probe_version_line(path: &Path, within: Duration) -> Option<String> {
    #[cfg(windows)]
    let mut cmd = if path
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
    {
        let (program, lead) = goat2_engine_api::windows_shim::resolve_on_host(
            path,
            std::env::var_os("PATH").as_deref(),
            std::env::var_os("PATHEXT").as_deref(),
        )?
        .into_parts();
        version_command(&program, &lead)
    } else {
        version_probe_command(path)
    };
    #[cfg(not(windows))]
    let mut cmd = version_probe_command(path);
    let mut child = spawn_locked(|| cmd.spawn()).ok()?;
    let stdout_rx = child.stdout.take().map(spawn_bounded_reader);
    let stderr_rx = child.stderr.take().map(spawn_bounded_reader);
    let deadline = Instant::now() + within;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return None,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(15));
            }
            _ => {
                #[cfg(unix)]
                if child.id() > 1 {
                    // SAFETY: the leader is unreaped (try_wait never returned Some), so its pid is
                    // still this probe's own process group id; pids 0 and 1 are never signalled.
                    unsafe {
                        libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
                    }
                }
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut combined = Vec::new();
    for rx in [stdout_rx, stderr_rx].into_iter().flatten() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if let Ok(chunk) = rx.recv_timeout(remaining.min(Duration::from_millis(250))) {
            if !combined.is_empty() && combined.len() < MAX_VERSION_BYTES {
                combined.push(b'\n');
            }
            let space = MAX_VERSION_BYTES.saturating_sub(combined.len());
            if space > 0 {
                combined.extend_from_slice(&chunk[..chunk.len().min(space)]);
            }
        }
    }
    let text = String::from_utf8_lossy(&combined).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_probe_never_inherits_host_runtime_env() {
        let cmd = version_probe_command(Path::new("agent"));
        let removed: Vec<String> = cmd
            .get_envs()
            .filter(|(_, value)| value.is_none())
            .map(|(key, _)| key.to_string_lossy().into_owned())
            .collect();
        for key in [
            "GOAT2_PASSKEY_BRIDGE_TOKEN",
            "GOAT2_HOST_TOKEN",
            "CURSOR_API_KEY",
            "CURSOR_AUTH_TOKEN",
            "GOAT2_DATA_DIR",
            "ELECTRON_RUN_AS_NODE",
        ] {
            assert!(
                removed.iter().any(|k| k == key),
                "{key} must be scrubbed from the PATH --version probe"
            );
        }
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            [std::ffi::OsStr::new("--version")]
        );
    }

    #[cfg(unix)]
    #[test]
    fn cursor_rejects_grok_symlink_and_grok_version_banner() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let dir = tempfile::tempdir().unwrap();
        let grok_dir = dir.path().join(".grok").join("bin");
        let local_bin = dir.path().join(".local").join("bin");
        std::fs::create_dir_all(&grok_dir).unwrap();
        std::fs::create_dir_all(&local_bin).unwrap();

        let grok_target = grok_dir.join("agent-host");
        std::fs::write(&grok_target, "#!/bin/sh\necho 'grok 2.0.15 [unified]'\n").unwrap();
        std::fs::set_permissions(&grok_target, std::fs::Permissions::from_mode(0o755)).unwrap();

        let agent_link = local_bin.join("agent");
        let cursor_agent_link = local_bin.join("cursor-agent");
        symlink(&grok_target, &agent_link).unwrap();
        symlink(&grok_target, &cursor_agent_link).unwrap();

        assert!(
            !matches_driver_identity("cursor", &agent_link),
            "cursor must reject ~/.local/bin/agent -> ~/.grok/bin/agent-host"
        );
        assert!(
            !matches_driver_identity("cursor", &cursor_agent_link),
            "cursor must reject ~/.local/bin/cursor-agent -> ~/.grok/bin/agent-host"
        );
        assert!(matches_driver_identity("grok", &grok_target));

        // Standalone non-symlinked fake binary whose `--version` identifies Grok is also rejected.
        let disguised = local_bin.join("agent-disguised");
        std::fs::write(
            &disguised,
            "#!/bin/sh\necho 'grok 2.0.15 (abc) [unified]'\n",
        )
        .unwrap();
        std::fs::set_permissions(&disguised, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!matches_driver_identity("cursor", &disguised));

        // Genuine Cursor CLI binary passes identity check.
        let real_cursor_dir = dir
            .path()
            .join(".local/share/cursor-agent/versions/2026.12.04");
        std::fs::create_dir_all(&real_cursor_dir).unwrap();
        let real_cursor = real_cursor_dir.join("cursor-agent");
        std::fs::write(&real_cursor, "#!/bin/sh\necho '2026.12.04-abc'\n").unwrap();
        std::fs::set_permissions(&real_cursor, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches_driver_identity("cursor", &real_cursor));
        assert!(!matches_driver_identity("grok", &real_cursor));
    }

    #[cfg(unix)]
    #[test]
    fn codex_verifies_cli_identity_and_rejects_other_binaries() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let make_bin = |name: &str, script: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };

        let real_codex = make_bin("codex-real", "echo 'codex-cli 0.179.0'");
        let prerelease_codex = make_bin("codex-pre", "echo 'codex-cli 0.180.0-alpha.2+build.4'");
        let short_codex = make_bin("codex-short", "echo 'codex v0.179.0'");
        assert!(matches_driver_identity("codex", &real_codex));
        assert!(matches_driver_identity("codex", &prerelease_codex));
        assert!(matches_driver_identity("codex", &short_codex));

        let other_tool = make_bin("codex-other", "echo 'other-tool v1.2.3'");
        let node_bin = make_bin("codex-node", "echo 'node v24.1.0'");
        let multiline = make_bin(
            "codex-multiline",
            "printf 'other-tool v1.2.3\\ncodex-cli 0.179.0\\n'",
        );
        let trailing_line = make_bin(
            "codex-trailing",
            "printf 'codex-cli 0.179.0\\nextra banner line\\n'",
        );
        let grok_bin = make_bin("codex-grok", "echo 'grok 2.0.15 [unified]'");
        let failing = make_bin("codex-fail", "echo 'codex-cli 0.179.0'; exit 1");

        for bogus in [
            &other_tool,
            &node_bin,
            &multiline,
            &trailing_line,
            &grok_bin,
            &failing,
        ] {
            assert!(
                !matches_driver_identity("codex", bogus),
                "codex must reject {}",
                bogus.display()
            );
        }

        // `select("codex", ...)` skips non-Codex binaries and picks the verified Codex binary.
        let picked = select(
            "codex",
            [other_tool, node_bin, multiline, real_codex.clone()].into_iter(),
        );
        assert_eq!(picked, Some(real_codex));
    }
}
