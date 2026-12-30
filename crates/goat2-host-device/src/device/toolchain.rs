//! Pinned device toolchain management (`expo-device-hub`).
//!
//! Port of GOAT 1 `DeviceToolchain.ts` and `deviceToolMaintenance.ts` (`916b5ccc1b2`).
//! Loads exact pinned package versions from `apps/server/src/device/deviceToolVersions.json`
//! at compile time, installs lazily into `<dataDir>/tools/<pkg>/<ver>/` via atomic temp staging
//! + `.install-complete` sentinel, and reports local host platform/tool diagnostics.

#[cfg(not(windows))]
use std::path::Path;
use std::time::Duration;

use tokio::process::Command;

use super::{DeviceHostDiagnostics, DevicePlatform, DevicePlatformAvailability};

mod install;
mod path_lookup;
mod paths;

pub use install::{ensure_device_hub, inspect_tool_versions, prune_old_tool_versions};
pub(crate) use path_lookup::android_platform_availability_from;
pub use path_lookup::{
    AndroidSdkDiscovery, AndroidSdkInfo, AndroidTool, android_avds_available,
    device_host_env_overrides_os, discover_android_sdk, find_android_java_home, find_android_sdk,
    find_android_sdk_root, find_command_on_path, is_command_available, resolve_node_executable,
};
pub use paths::{
    DEVICE_HUB_PACKAGE, DeviceHelperPaths, DeviceToolKind, DeviceToolPaths, PinnedToolVersions,
    device_hub_version, device_state_dir, hub_tool_paths, is_device_hub_installed,
    is_tool_installed_at, pinned_versions, resolve_helper_paths, staging_dir_path, tool_paths_for,
};

const INSTALL_TIMEOUT: Duration = Duration::from_secs(10 * 60);

pub(super) enum InstallerSpawnError {
    NotFound,
    Other(String),
}

// `vault_fence_starts.rs` pins this `Command::new` and its `fenced_start::` guard to this file.
pub(super) async fn run_installer_command(
    program: &str,
    args: &[&str],
) -> Result<std::process::Output, InstallerSpawnError> {
    // A bare `npm` never reaches Node's `npm.cmd` on Windows: std appends only `.exe`. Spawn the
    // PATHEXT match from an absolute PATH entry instead; std quotes a `.cmd` target's arguments and
    // refuses ones cmd.exe would reinterpret (docs/design/windows-landmine-audit.md WA-2).
    #[cfg(windows)]
    let target = find_command_on_path(program).ok_or(InstallerSpawnError::NotFound)?;
    #[cfg(not(windows))]
    let target = goat2_host_kit::fenced_start::unchangeable(Path::new(program))
        .await
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => InstallerSpawnError::NotFound,
            _ => InstallerSpawnError::Other(error.to_string()),
        })?;
    let mut cmd = Command::new(target);
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    cmd.no_console_window();
    cmd.args(args)
        .env("FORCE_COLOR", "0")
        .env("NO_COLOR", "1")
        .kill_on_drop(true);
    // On Windows the job in `tree` holds npm and every lifecycle script it starts: it is closed
    // when npm exits (a script holding the pipes cannot stall the read) and dropped with this
    // future on a timeout, which ends them all (WA-3).
    cmd.stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let spawned = goat2_engine_api::spawn_guard::ProcessTree::spawn(&mut cmd, |cmd| {
        goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
    });
    let fut = async move {
        let (child, tree) = spawned?;
        tree.wait_with_output(child).await
    };
    match tokio::time::timeout(INSTALL_TIMEOUT, fut).await {
        Ok(Ok(out)) => Ok(out),
        Ok(Err(err)) if err.kind() == std::io::ErrorKind::NotFound => {
            Err(InstallerSpawnError::NotFound)
        }
        Ok(Err(err)) => Err(InstallerSpawnError::Other(err.to_string())),
        Err(_) => Err(InstallerSpawnError::Other(format!(
            "{program} timed out after {} seconds",
            INSTALL_TIMEOUT.as_secs()
        ))),
    }
}

/// Evaluate platform availability matching v1 `LocalDeviceHost.ts:108-122`.
pub fn platform_availability(platform: DevicePlatform) -> DevicePlatformAvailability {
    match platform {
        DevicePlatform::Ios => {
            if !cfg!(target_os = "macos") {
                return DevicePlatformAvailability {
                    platform,
                    available: false,
                    reason: Some("iOS Simulators need macOS with Xcode.".to_owned()),
                };
            }
            if !is_command_available("xcrun") {
                return DevicePlatformAvailability {
                    platform,
                    available: false,
                    reason: Some("Xcode command line tools were not found.".to_owned()),
                };
            }
            DevicePlatformAvailability {
                platform,
                available: true,
                reason: None,
            }
        }
        DevicePlatform::Android => android_platform_availability_from(&discover_android_sdk()),
    }
}

/// Produce local host diagnostics (xcrun, node, platform availability).
pub fn diagnose_local_host() -> DeviceHostDiagnostics {
    let xcrun_available = cfg!(target_os = "macos") && is_command_available("xcrun");
    let node_path = resolve_node_executable();
    let node_available = node_path.is_some();
    let platforms = vec![
        platform_availability(DevicePlatform::Ios),
        platform_availability(DevicePlatform::Android),
    ];
    let detail = if !node_available {
        Some("Node.js was not found on PATH. Local device support requires Node.js.".to_owned())
    } else if !platforms.iter().any(|p| p.available) {
        platforms.iter().find_map(|p| p.reason.clone())
    } else {
        None
    };
    DeviceHostDiagnostics {
        xcrun_available,
        node_available,
        node_path: node_path.map(|p| p.to_string_lossy().into_owned()),
        platforms,
        detail,
    }
}

#[cfg(test)]
mod tests {
    use super::{path_lookup::windows_command_on_path, paths::HUB_ENTRY, *};
    use std::path::{Path, PathBuf};

    /// A bare `npm` must reach Node's `npm.cmd` on Windows: std appends only `.exe` to a bare
    /// program, so before WA-2 every device tool install there failed with NotFound
    /// (docs/design/windows-landmine-audit.md, spawn-npm-enoent-einval).
    #[cfg(windows)]
    #[ignore = "needs Node's npm on PATH; run on a Windows machine with --ignored"]
    #[tokio::test]
    async fn bare_npm_runs_on_windows() {
        let out = match run_installer_command("npm", &["--version"]).await {
            Ok(out) => out,
            Err(InstallerSpawnError::NotFound) => panic!("npm not found"),
            Err(InstallerSpawnError::Other(e)) => panic!("npm failed to start: {e}"),
        };
        assert!(
            out.status.success(),
            "npm --version exited {:?}",
            out.status
        );
        assert!(!String::from_utf8_lossy(&out.stdout).trim().is_empty());
    }

    /// npm (here cmd.exe) exits while a lifecycle script it started still holds stdout: the
    /// install returns instead of waiting on the pipe, and the script ends with it
    /// (docs/design/windows-landmine-audit.md WA-3, reviews r1 and r2).
    #[cfg(windows)]
    #[tokio::test]
    async fn an_installer_returns_when_its_script_keeps_the_pipe() {
        let dir = std::env::temp_dir().join(format!("goat2-wa3-install-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let pid_file = dir.join("script.pid");
        // The script is a PowerShell started with `start /b`, so it inherits the installer's
        // stdout; it writes its own pid, then sleeps holding the pipe. The installer (cmd.exe)
        // waits for that pid file before it exits, so the script is running when it does.
        let script = format!(
            "Set-Content -LiteralPath '{}' -Value $PID; Start-Sleep -Seconds 60",
            pid_file.display()
        );
        let wait = format!(
            "while (-not (Test-Path -LiteralPath '{}')) {{ Start-Sleep -Milliseconds 50 }}",
            pid_file.display()
        );
        let args: Vec<String> = [
            "/d",
            "/c",
            "start",
            "/b",
            "powershell",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
        ]
        .into_iter()
        .map(String::from)
        .chain([script, "&".into(), "powershell".into(), "-NoProfile".into()])
        .chain(["-NonInteractive".into(), "-Command".into(), wait])
        .collect();
        let mut run = std::pin::pin!(async {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            run_installer_command("cmd", &args)
                .await
                .map_err(|e| match e {
                    InstallerSpawnError::NotFound => "not found".to_owned(),
                    InstallerSpawnError::Other(e) => e,
                })
        });
        // The script proves it started before any deadline is armed (AGENTS.md); the install runs
        // meanwhile (it may end right after the pid file appeared).
        let started_by = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let ready = async {
            loop {
                let pid = std::fs::read_to_string(&pid_file)
                    .ok()
                    .and_then(|text| text.trim().parse::<u32>().ok());
                if let Some(pid) = pid {
                    break pid;
                }
                if std::time::Instant::now() >= started_by {
                    panic!("the installer's script never started");
                }
                // discipline-allow: test-fixed-sleep bounded poll for the script's pid file, not a timing assumption
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        };
        let mut ended = None;
        let script_pid = tokio::select! {
            pid = ready => pid,
            result = run.as_mut() => {
                let pid = std::fs::read_to_string(&pid_file)
                    .ok()
                    .and_then(|text| text.trim().parse::<u32>().ok());
                ended = Some(result);
                pid.expect("the install ended before its script started")
            }
        };
        let finished = match ended {
            Some(result) => Ok(result),
            None => tokio::time::timeout(std::time::Duration::from_secs(20), run).await,
        };
        let alive = || {
            let out = std::process::Command::new("tasklist")
                .args(["/FI", &format!("PID eq {script_pid}"), "/FO", "CSV", "/NH"])
                .output()
                .expect("tasklist runs");
            String::from_utf8_lossy(&out.stdout).contains(&format!("\"{script_pid}\""))
        };
        let gone_by = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while alive() && std::time::Instant::now() < gone_by {
            // discipline-allow: test-fixed-sleep bounded poll for the script's exit
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        let survived = alive();
        if survived {
            let _ = std::process::Command::new("taskkill")
                .args(["/PID", &script_pid.to_string(), "/F"])
                .status();
        }
        let _ = std::fs::remove_dir_all(&dir);
        let result = finished.expect("the install waited on its script's pipe");
        assert!(
            result.as_ref().is_ok_and(|out| out.status.success()),
            "the install failed"
        );
        assert!(!survived, "the script outlived the install");
    }

    fn files(paths: &[&str]) -> impl Fn(&Path) -> bool {
        let set: std::collections::HashSet<String> =
            paths.iter().map(|p| (*p).to_owned()).collect();
        move |p: &Path| set.contains(p.to_string_lossy().as_ref())
    }

    #[test]
    fn windows_lookup_takes_pathext_order_never_the_bare_shim() {
        let is_file = files(&[
            r"C:\nodejs\npm",
            r"C:\nodejs\npm.ps1",
            r"C:\nodejs\npm.cmd",
            r"C:\nodejs\node.exe",
        ]);
        let path = std::ffi::OsStr::new(r"C:\nodejs");
        let find = |name: &str, pathext: Option<&str>| {
            windows_command_on_path(
                name,
                Some(path),
                pathext.map(std::ffi::OsStr::new),
                &is_file,
            )
        };
        assert_eq!(find("npm", None), Some(PathBuf::from(r"C:\nodejs\npm.cmd")));
        assert_eq!(
            find("node", None),
            Some(PathBuf::from(r"C:\nodejs\node.exe"))
        );
        assert_eq!(
            find("npm", Some(".COM;.EXE;.PS1;.CMD")),
            Some(PathBuf::from(r"C:\nodejs\npm.cmd"))
        );
        assert_eq!(find("npm", Some(".PS1;.JS")), None);
        assert_eq!(
            find("npm.cmd", None),
            Some(PathBuf::from(r"C:\nodejs\npm.cmd"))
        );
        assert_eq!(find("pnpm", None), None);
        let upper = files(&[r"C:\npm-global\codex.CMD"]);
        assert_eq!(
            windows_command_on_path(
                "codex",
                Some(std::ffi::OsStr::new(r"C:\npm-global")),
                None,
                &upper
            ),
            Some(PathBuf::from(r"C:\npm-global\codex.CMD"))
        );
    }

    #[test]
    fn windows_lookup_reads_quoted_path_entries() {
        let is_file = files(&[r"C:\a;b\node.exe"]);
        let path = std::ffi::OsStr::new(r#"C:\x;"C:\a;b";C:\y"#);
        assert_eq!(
            windows_command_on_path("node", Some(path), None, &is_file),
            Some(PathBuf::from(r"C:\a;b\node.exe"))
        );
    }

    /// A hand-edited PATH with an unmatched quote hides nothing after it: Windows' own process
    /// search does not read quotes (fuck-powershell path-unmatched-quote-swallows, WA-7).
    #[test]
    fn windows_lookup_survives_an_unmatched_quote() {
        let is_file = files(&[r"C:\nodejs\node.exe"]);
        let path = std::ffi::OsStr::new(r#"C:\x;"C:\broken;C:\nodejs"#);
        assert_eq!(
            windows_command_on_path("node", Some(path), None, &is_file),
            Some(PathBuf::from(r"C:\nodejs\node.exe"))
        );
    }

    #[test]
    fn windows_lookup_skips_relative_and_empty_path_entries() {
        let is_file = files(&[
            r".\node.exe",
            r"node.exe",
            r"tools\node.exe",
            r"D:\node\node.exe",
        ]);
        let path = std::ffi::OsStr::new(r".;;tools;D:\node\");
        assert_eq!(
            windows_command_on_path("node", Some(path), None, &is_file),
            Some(PathBuf::from(r"D:\node\node.exe"))
        );
        let unc = files(&[r"\\server\share\node.exe"]);
        assert_eq!(
            windows_command_on_path(
                "node",
                Some(std::ffi::OsStr::new(r"\\server\share")),
                None,
                &unc
            ),
            Some(PathBuf::from(r"\\server\share\node.exe"))
        );
    }

    #[test]
    fn pinned_versions_match_embedded_json() {
        let versions = pinned_versions();
        assert_eq!(versions.expo_device_hub, "0.19.1");
        assert_eq!(device_hub_version(), "0.19.1");
    }

    #[test]
    fn install_complete_detection_requires_both_entry_and_matching_sentinel() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = hub_tool_paths(tmp.path());
        assert!(!is_tool_installed_at(&paths, device_hub_version()));

        // Entry alone without sentinel is incomplete.
        std::fs::create_dir_all(paths.entry_path.parent().unwrap()).unwrap();
        std::fs::write(&paths.entry_path, "// entry").unwrap();
        assert!(!is_tool_installed_at(&paths, device_hub_version()));

        // Sentinel with wrong version is incomplete.
        std::fs::write(&paths.sentinel_path, "0.0.1\n").unwrap();
        assert!(!is_tool_installed_at(&paths, device_hub_version()));

        // Sentinel matching pinned version marks install complete.
        std::fs::write(&paths.sentinel_path, format!("{}\n", device_hub_version())).unwrap();
        assert!(is_tool_installed_at(&paths, device_hub_version()));
        assert!(is_device_hub_installed(tmp.path()));
    }

    #[test]
    fn atomic_staging_path_is_sibling_of_install_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = hub_tool_paths(tmp.path());
        let staging = staging_dir_path(&paths.install_dir, "abc123");
        assert_eq!(staging.parent(), paths.install_dir.parent());
        assert_eq!(
            staging.file_name().and_then(|n| n.to_str()),
            Some(".staging-abc123")
        );
        assert!(
            paths
                .entry_path
                .ends_with("node_modules/expo-device-hub/dist/server/cli.mjs")
        );
    }

    #[test]
    fn inspect_tool_versions_ignores_partial_and_sorts_valid() {
        let tmp = tempfile::tempdir().unwrap();
        for ver in ["0.18.0", "0.19.1"] {
            let paths = tool_paths_for(tmp.path(), DEVICE_HUB_PACKAGE, ver, HUB_ENTRY);
            std::fs::create_dir_all(paths.entry_path.parent().unwrap()).unwrap();
            std::fs::write(&paths.entry_path, "// cli").unwrap();
            std::fs::write(&paths.sentinel_path, format!("{ver}\n")).unwrap();
        }
        // Staging dir and unverified version must be ignored.
        let tools = tmp.path().join("tools").join(DEVICE_HUB_PACKAGE);
        std::fs::create_dir_all(tools.join(".staging-x")).unwrap();
        let partial = tool_paths_for(tmp.path(), DEVICE_HUB_PACKAGE, "0.17.0", HUB_ENTRY);
        std::fs::create_dir_all(partial.entry_path.parent().unwrap()).unwrap();
        std::fs::write(&partial.entry_path, "// partial").unwrap();

        let inspected = inspect_tool_versions(tmp.path(), Some("0.19.1"));
        assert_eq!(inspected.hub.required_version, "0.19.1");
        assert_eq!(inspected.hub.installed_versions, vec!["0.18.0", "0.19.1"]);
        assert_eq!(inspected.hub.running_version.as_deref(), Some("0.19.1"));
        assert!(inspected.agent.required_version.is_empty());
        assert!(inspected.agent.installed_versions.is_empty());
        assert!(inspected.agent.running_version.is_none());
    }

    #[test]
    fn helper_paths_detect_vendored_serve_sim_files() {
        let tmp = tempfile::tempdir().unwrap();
        let hub = hub_tool_paths(tmp.path());
        let missing = resolve_helper_paths(&hub);
        assert!(missing.serve_sim_ax_settings.is_none());
        assert!(missing.serve_sim_cli.is_none());

        let dist = hub
            .install_dir
            .join("node_modules")
            .join(DEVICE_HUB_PACKAGE)
            .join("vendor")
            .join("serve-sim")
            .join("dist");
        std::fs::create_dir_all(dist.join("simax")).unwrap();
        std::fs::write(dist.join("simax").join("serve-sim-ax-settings"), "bin").unwrap();
        std::fs::write(dist.join("serve-sim.js"), "js").unwrap();

        let found = resolve_helper_paths(&hub);
        assert!(found.serve_sim_ax_settings.is_some());
        assert!(found.serve_sim_cli.is_some());
    }

    #[test]
    fn android_platform_availability_reports_missing_adb_and_places_tried() {
        let missing = AndroidSdkDiscovery {
            sdk: None,
            env_hints: vec![("ANDROID_HOME", None), ("ANDROID_SDK_ROOT", None)],
            adb_tried: vec![PathBuf::from(
                "/Users/mini/Library/Android/sdk/platform-tools/adb",
            )],
            emulator_tried: Vec::new(),
            avdmanager_tried: Vec::new(),
            path_dir_count: 2,
            platform: "macos",
        };
        let avail = android_platform_availability_from(&missing);
        assert!(!avail.available);
        let reason = avail
            .reason
            .expect("unavailable Android must include reason");
        assert!(reason.contains("adb"), "{reason}");
        assert!(
            reason.contains("/Users/mini/Library/Android/sdk/platform-tools/adb"),
            "{reason}"
        );
    }
}
