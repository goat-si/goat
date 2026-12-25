//! The live backend's OpenCodex Desktop headless update and Claude Code direct retry (#4748, OpenCodex
//! update --desktop).

use super::live_backend_fence::FencedUpdate;
use super::*;

impl LiveFleetBackend {
    /// [Self::opencodex_role] on Windows: the Desktop or native `ocx.exe`, or an npm `ocx.cmd`
    /// resolved via its cmd-shim without `cmd.exe`, started natively.
    pub(super) async fn opencodex_role_windows(
        &self,
        install: &RuntimeInstall,
        login_path: Option<&str>,
    ) -> RoleRead {
        let mut last = RoleRead::Unknown("no OpenCodex command to ask".into());
        let cmd_path = std::path::Path::new(&install.command);
        let (program, lead): (std::path::PathBuf, Vec<std::ffi::OsString>) = if cmd_path
            .extension()
            .and_then(std::ffi::OsStr::to_str)
            .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
        {
            match goat2_engine_api::windows_shim::resolve_on_host(
                cmd_path,
                login_path.map(std::ffi::OsStr::new),
                std::env::var_os("PATHEXT").as_deref(),
            ) {
                Some(launch) => launch.into_parts(),
                None => (cmd_path.to_path_buf(), Vec::new()),
            }
        } else {
            (cmd_path.to_path_buf(), Vec::new())
        };
        for args in [&["link", "status", "--json"][..], &["status", "--json"][..]] {
            let mut cmd = crate::service::runtime_install_windows::native_command(&program);
            cmd.args(&lead).args(args).kill_on_drop(true);
            if let Some(path) = login_path {
                cmd.env("PATH", path);
            }
            let output = tokio::time::timeout(
                self.command_timeout,
                goat2_engine_api::spawn_guard::tokio_output_in_tree(&mut cmd),
            )
            .await;
            last = match output {
                Ok(Ok(out)) => {
                    let out = ScriptOutput::from(out);
                    read_opencodex_role(out.code == Some(0), &out.stdout)
                }
                Ok(Err(e)) => RoleRead::Unknown(format!("could not start ocx: {e}")),
                Err(_) => RoleRead::Unknown("ocx did not answer in time".into()),
            };
            if last.role().is_some() || matches!(last, RoleRead::Standalone) {
                break;
            }
        }
        last
    }

    /// Asks an OpenCodex Desktop install's own ocx whether it updates headlessly here
    /// (`ocx update --desktop --check --json`, OpenCodex 2.100.4+). None for any other install, and
    /// when that ocx has no headless Desktop updater on this OS (it answers usage, exit 64): the
    /// install then stays the app's ([runtime_install::DESKTOP_MANAGED]). Some((exit code, result))
    /// for exit 0 (up to date or an update available) and 2 (installed, old runtime still serving;
    /// [promote_desktop] decides whether the apply can replace it).
    pub(super) async fn desktop_headless_check(
        &self,
        target: &FleetTarget,
        install: &RuntimeInstall,
        login_path: Option<&str>,
    ) -> Option<(i32, runtime_install::DesktopHeadless)> {
        if install.kind != runtime_install::InstallKind::OpenCodexDesktop {
            return None;
        }
        let login_path = login_path?;
        let out = if self.windows_local(target) {
            if !install.command.to_ascii_lowercase().ends_with("ocx.exe") {
                return None;
            }
            let native = crate::service::runtime_install_windows::desktop_headless(
                install, login_path, true,
            );
            let mut cmd = native.command();
            cmd.kill_on_drop(true);
            let output = tokio::time::timeout(
                self.command_timeout,
                goat2_engine_api::spawn_guard::tokio_output_in_tree(&mut cmd),
            )
            .await
            .ok()?
            .ok()?;
            ScriptOutput::from(output)
        } else {
            if !runs_ocx(install) {
                return None;
            }
            let script = runtime_install::desktop_headless_command(install, login_path, true);
            self.run_runtime_script(target, &script, self.command_timeout)
                .await
                .ok()?
        };
        let code = out.code.filter(|code| matches!(code, 0 | 2))?;
        runtime_install::parse_desktop_headless(&out.stdout).map(|result| (code, result))
    }

    /// Runs Claude Code's native update once more without the proxy its settings name (#4748):
    /// POSIX through [runtime_install::claude_direct_retry], Windows natively with a temporary
    /// `CLAUDE_CONFIG_DIR` removed when the update ended. None for any other install. `wait` is
    /// what the apply's budget leaves for it (#4769).
    pub(super) async fn claude_direct_retry(
        &self,
        target: &FleetTarget,
        install: &RuntimeInstall,
        login_path: &str,
        windows: bool,
        wait: Result<Duration, String>,
        fenced: Option<&FencedUpdate>,
    ) -> Option<Result<ScriptOutput, String>> {
        if !windows {
            let retry = runtime_install::claude_direct_retry(install, login_path)?;
            let wait = match wait {
                Ok(wait) => wait,
                Err(why) => return Some(Err(why)),
            };
            let script = match fenced.map(|fenced| fenced.around(install, &retry.script)) {
                Some(Ok(script)) => script,
                Some(Err(why)) => return Some(Err(why)),
                None => retry.script,
            };
            let script = match locked_program(install) {
                Some(program) => under_cli_lock(&script, program, wait),
                None => script,
            };
            let hold = fenced.map(FencedUpdate::hold);
            return Some(
                self.run_update_script(target, &install.row, &script, wait, hold)
                    .await,
            );
        }
        if install.runtime != "claude"
            || !matches!(
                install.kind,
                runtime_install::InstallKind::SelfUpdating { .. }
            )
        {
            return None;
        }
        let wait = match wait {
            Ok(wait) => wait,
            Err(why) => return Some(Err(why)),
        };
        let hold: Option<Box<dyn std::any::Any + Send>> = match locked_program(install) {
            Some(program) => match self.local_cli_lock(program, wait).await {
                Ok(held) => Some(Box::new(held)),
                Err(why) => return Some(Err(why)),
            },
            None => None,
        };
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let config =
            std::env::temp_dir().join(format!("goat-claude-update.{}.{nanos}", std::process::id()));
        if let Err(e) = std::fs::create_dir(&config) {
            return Some(Err(format!("could not make a temporary folder: {e}")));
        }
        let native = crate::service::runtime_install_windows::claude_direct_retry(
            install, login_path, &config,
        )?;
        let result = self
            .run_update_child(target, &install.row, Ok(native.command()), wait, hold)
            .await;
        // Still running after the wait: the folder stays (in the system temp) for the update using it.
        if result.is_ok() {
            let _ = std::fs::remove_dir_all(&config);
        }
        Some(result)
    }
}

/// Turns an OpenCodex Desktop row into what its own ocx answered: headless when the check reported
/// an install it can update (Some(latest version) to offer). Exit 2 (`old-runtime-serving`: the
/// installed version is current but an older runtime still serves) is offered as headless too where
/// `ocx update --desktop --json` replaces that runtime itself, which is Windows only (OpenCodex
/// src/desktop-update/headless.ts restarts a stale runtime there and reports `runtime-replaced`, and
/// on macOS and Linux only reports it again with its owner's command): the row's current version
/// becomes the serving one and the offer the installed one, so it never reads as up to date. Anywhere
/// else exit 2 is refused with ocx's own words. None leaves the row as it was.
pub(super) fn promote_desktop(
    install: &mut RuntimeInstall,
    check: Option<&(i32, runtime_install::DesktopHeadless)>,
) -> Option<String> {
    let (code, result) = check?;
    if *code == 2 || result.outcome == "old-runtime-serving" {
        if let Some(serving) = replaceable_stale_runtime(*code, result) {
            install.kind = runtime_install::InstallKind::OpenCodexDesktopHeadless;
            install.version_text = serving.to_owned();
            return Some(result.installed_version.clone());
        }
        let said = crate::ssh::host_prepare::command_output_text(&result.message, None, 400);
        install.kind = runtime_install::InstallKind::Refused(if said.is_empty() {
            STALE_RUNTIME_FALLBACK.to_owned()
        } else {
            said
        });
        return None;
    }
    install.kind = runtime_install::InstallKind::OpenCodexDesktopHeadless;
    result.target_version.clone().or_else(|| {
        (!result.installed_version.is_empty()).then(|| result.installed_version.clone())
    })
}

/// What a stale-runtime refusal says when OpenCodex printed no message (the restart advice of its
/// macOS and Linux appliers, OpenCodex src/desktop-update/macos.ts and linux.ts).
const STALE_RUNTIME_FALLBACK: &str = "OpenCodex Desktop is installed, but an older runtime still serves. Quit and reopen OpenCodex Desktop (on Linux, run ocx service restart if a background service runs the proxy).";

/// The serving version of an exit-2 check that `ocx update --desktop --json` can finish: outcome
/// `old-runtime-serving` on Windows, with a serving runtime older than the installed version.
fn replaceable_stale_runtime(code: i32, result: &runtime_install::DesktopHeadless) -> Option<&str> {
    let serving = result.serving_version.as_deref()?;
    let older = runtime_install::version_triple(serving)?
        < runtime_install::version_triple(&result.installed_version)?;
    (code == 2
        && result.outcome == "old-runtime-serving"
        && result.platform.as_deref() == Some("windows")
        && older)
        .then_some(serving)
}

/// Whether a finished `ocx update --desktop --json` updated the install: exit 0 with outcome
/// `updated`, `runtime-replaced` or `up-to-date`. Err is OpenCodex's own message (redacted and
/// bounded) with the meaning of its exit code.
pub(super) fn check_desktop_headless_result(out: &ScriptOutput) -> Result<(), String> {
    let result = runtime_install::parse_desktop_headless(&out.stdout);
    let done = matches!(
        result.as_ref().map(|r| r.outcome.as_str()),
        Some("updated" | "runtime-replaced" | "up-to-date")
    );
    if out.code == Some(0) && done {
        return Ok(());
    }
    let meaning = match out.code {
        Some(1) => "nothing was installed",
        Some(2) => "the new version is installed but the old runtime still serves",
        Some(3) => "OpenCodex could not confirm the outcome; check again later",
        Some(64) => "this OpenCodex has no headless Desktop updater here",
        _ => "OpenCodex did not report a finished update",
    };
    let said = result
        .map(|r| crate::ssh::host_prepare::command_output_text(&r.message, None, 400))
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| out.failure());
    Err(format!(
        "exited with code {}: {meaning} ({said})",
        out.code
            .map_or_else(|| "none".to_owned(), |c| c.to_string())
    ))
}
