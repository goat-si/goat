//! iOS Simulator `xcrun simctl` + `serve-sim` typed actions and settings reader.
//!
//! Port of GOAT 1 `DeviceActions.ts` (`916b5ccc1b2`). Never uses `sh -c`; validates all
//! identifiers and runs direct `Command::new(...).arg(...)` invocations.

use goat2_engine_api::vault_fence::program::FoundProgram;
use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use super::operations::{bound_diagnostics, validate_udid};
use super::toolchain::{DeviceHelperPaths, device_host_env_overrides_os};
use super::{
    DeviceActionInput, DeviceAppearance, DeviceColorFilter, DeviceDetail, DeviceError,
    DeviceLiquidGlass, DevicePermission, DevicePermissionDecision, DevicePlatform, DeviceSettings,
    DeviceTextSize, DeviceToggleSetting,
};

pub(crate) const ACTION_TIMEOUT: Duration = Duration::from_secs(20);

pub(crate) fn validate_app_id(app_id: &str) -> Result<(), DeviceError> {
    if app_id.is_empty()
        || app_id.len() > 256
        || app_id.starts_with('-')
        || !app_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':'))
    {
        return Err(DeviceError::invalid_input(format!(
            "Invalid application identifier: {app_id}"
        )));
    }
    Ok(())
}

pub(crate) fn validate_open_url(raw: &str) -> Result<(), DeviceError> {
    let invalid = || {
        DeviceError::invalid_input(
            "Use an absolute https:// or http:// URL with a host and no credentials, whitespace or control characters.",
        )
    };
    // The device receives the original string. Reject forms that the URL parser would
    // silently repair, including missing slashes, empty userinfo and backslashes.
    if raw.len() > 4096
        || raw.contains('\\')
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(invalid());
    }
    let (scheme, rest) = raw.split_once("://").ok_or_else(invalid)?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if !(scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        || authority.is_empty()
        || authority.contains(['@', '%'])
        || authority.ends_with(':')
    {
        return Err(invalid());
    }
    // Escaped spaces in paths and queries are fine. Invalid escapes and encoded
    // ASCII controls (including CR/LF) are not.
    for escape in rest.split('%').skip(1) {
        let byte = escape.get(..2).and_then(|s| u8::from_str_radix(s, 16).ok());
        if byte.is_none_or(|b| b.is_ascii_control()) {
            return Err(invalid());
        }
    }
    let url = url::Url::parse(raw).map_err(|_| invalid())?;
    if !url.has_host() || !url.username().is_empty() || url.password().is_some() {
        return Err(invalid());
    }
    Ok(())
}

/// Read current simulator UI / accessibility settings via `xcrun simctl` and `serve-sim-ax-settings`.
pub async fn read_detail(
    helpers: &DeviceHelperPaths,
    host_id: &str,
    platform: DevicePlatform,
    device_id: &str,
) -> Result<DeviceDetail, DeviceError> {
    validate_udid(device_id)?;
    let (settings, foreground_app) = match platform {
        DevicePlatform::Ios => (read_ios_settings(helpers, device_id).await, None),
        DevicePlatform::Android => super::actions_android::read_android_detail(device_id).await,
    };
    Ok(DeviceDetail {
        host_id: host_id.to_owned(),
        device_id: device_id.to_owned(),
        settings,
        foreground_app,
        read_at: crate::util::now_rfc3339(),
    })
}

async fn read_ios_settings(helpers: &DeviceHelperPaths, udid: &str) -> DeviceSettings {
    let (appearance_res, size_res, contrast_res, ax_res) = tokio::join!(
        simctl_stdout(udid, &["ui", "appearance"]),
        simctl_stdout(udid, &["ui", "content_size"]),
        simctl_stdout(udid, &["ui", "increase_contrast"]),
        read_ax_status(helpers, udid),
    );
    let mut settings = DeviceSettings::default();
    if let Some(raw) = appearance_res {
        match raw.trim().to_ascii_lowercase().as_str() {
            "light" => settings.appearance = Some(DeviceAppearance::Light),
            "dark" => settings.appearance = Some(DeviceAppearance::Dark),
            _ => {}
        }
    }
    if let Some(raw) = size_res {
        let normalized = raw.trim().to_ascii_lowercase();
        if !normalized.is_empty() {
            settings.text_size = Some(text_size_from_ios(&normalized));
        }
    }
    if let Some(raw) = contrast_res {
        let normalized = raw.trim().to_ascii_lowercase();
        if !normalized.is_empty() {
            settings.increase_contrast = Some(normalized == "enabled");
        }
    }
    if let Some(ax) = ax_res {
        if let Some(v) = parse_on_off(ax.get("reduce-motion").map(String::as_str)) {
            settings.reduce_motion = Some(v);
        }
        if let Some(v) = parse_on_off(ax.get("reduce-transparency").map(String::as_str)) {
            settings.reduce_transparency = Some(v);
        }
        if let Some(v) = parse_on_off(ax.get("show-borders").map(String::as_str)) {
            settings.show_borders = Some(v);
        }
        if let Some(v) = parse_on_off(ax.get("voiceover").map(String::as_str)) {
            settings.voice_over = Some(v);
        }
        match ax.get("liquid-glass").map(String::as_str) {
            Some("clear") => settings.liquid_glass = Some(DeviceLiquidGlass::Clear),
            Some("tinted") => settings.liquid_glass = Some(DeviceLiquidGlass::Tinted),
            _ => {}
        }
        if let Some(cf) = ax.get("color-filter").and_then(|v| parse_color_filter(v)) {
            settings.color_filter = Some(cf);
        }
    }
    settings
}

async fn simctl_stdout(udid: &str, args: &[&str]) -> Option<String> {
    let mut full = Vec::with_capacity(args.len() + 2);
    full.push("simctl");
    if let Some((first, rest)) = args.split_first() {
        full.push(*first);
        full.push(udid);
        full.extend_from_slice(rest);
    }
    let output = run_direct_command("xcrun", &full, None, ACTION_TIMEOUT)
        .await
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

async fn read_ax_status(
    helpers: &DeviceHelperPaths,
    udid: &str,
) -> Option<HashMap<String, String>> {
    let helper = helpers.serve_sim_ax_settings.as_ref()?;
    let helper_str = helper.to_string_lossy();
    let output = run_direct_command(
        "xcrun",
        &["simctl", "spawn", udid, helper_str.as_ref(), "status"],
        None,
        ACTION_TIMEOUT,
    )
    .await
    .ok()?;
    if !output.status.success() {
        return None;
    }
    serde_json::from_slice::<HashMap<String, String>>(&output.stdout).ok()
}

fn parse_on_off(raw: Option<&str>) -> Option<bool> {
    match raw {
        Some("on") => Some(true),
        Some("off") => Some(false),
        _ => None,
    }
}

fn parse_color_filter(raw: &str) -> Option<DeviceColorFilter> {
    match raw {
        "none" => Some(DeviceColorFilter::None),
        "grayscale" => Some(DeviceColorFilter::Grayscale),
        "red-green" => Some(DeviceColorFilter::RedGreen),
        "green-red" => Some(DeviceColorFilter::GreenRed),
        "blue-yellow" => Some(DeviceColorFilter::BlueYellow),
        _ => None,
    }
}

fn text_size_to_ios(size: DeviceTextSize) -> &'static str {
    match size {
        DeviceTextSize::Small => "small",
        DeviceTextSize::Default => "large",
        DeviceTextSize::Large => "extra-extra-large",
        DeviceTextSize::ExtraLarge => "accessibility-large",
    }
}

fn text_size_from_ios(category: &str) -> DeviceTextSize {
    match category {
        "small" => DeviceTextSize::Small,
        "large" => DeviceTextSize::Default,
        "extra-extra-large" => DeviceTextSize::Large,
        "accessibility-large" => DeviceTextSize::ExtraLarge,
        c if c.starts_with("accessibility") => DeviceTextSize::ExtraLarge,
        "extra-small" | "medium" => DeviceTextSize::Small,
        c if c.contains("extra") => DeviceTextSize::Large,
        _ => DeviceTextSize::Default,
    }
}

/// Run a typed device control action matching v1 `DeviceActions.ts`.
pub async fn run_action(
    helpers: &DeviceHelperPaths,
    node_path: Option<&Path>,
    platform: DevicePlatform,
    input: &DeviceActionInput,
) -> Result<(), DeviceError> {
    validate_udid(input.device_id())?;
    if platform == DevicePlatform::Android {
        return super::actions_android::run_android_action(input).await;
    }
    match input {
        DeviceActionInput::SetAppearance {
            device_id, value, ..
        } => {
            run_simctl(
                device_id,
                &["ui", "appearance", value.as_str()],
                "appearance",
            )
            .await
        }
        DeviceActionInput::SetTextSize {
            device_id, value, ..
        } => {
            run_simctl(
                device_id,
                &["ui", "content_size", text_size_to_ios(*value)],
                "text size",
            )
            .await
        }
        DeviceActionInput::SetToggle {
            device_id,
            setting,
            value,
            ..
        } => match setting {
            DeviceToggleSetting::IncreaseContrast => {
                let state = if *value { "enabled" } else { "disabled" };
                run_simctl(
                    device_id,
                    &["ui", "increase_contrast", state],
                    "increase contrast",
                )
                .await
            }
            DeviceToggleSetting::ReduceMotion
            | DeviceToggleSetting::ReduceTransparency
            | DeviceToggleSetting::ShowBorders
            | DeviceToggleSetting::VoiceOver => {
                let opt = match setting {
                    DeviceToggleSetting::ReduceMotion => "reduce-motion",
                    DeviceToggleSetting::ReduceTransparency => "reduce-transparency",
                    DeviceToggleSetting::ShowBorders => "show-borders",
                    DeviceToggleSetting::VoiceOver => "voiceover",
                    _ => unreachable!(),
                };
                run_ax_settings(
                    helpers,
                    device_id,
                    &["set", opt, if *value { "on" } else { "off" }],
                )
                .await
            }
            DeviceToggleSetting::NetworkEnabled => Err(DeviceError::action_unavailable(
                "setToggle",
                DevicePlatform::Ios,
                "unsupported",
            )),
        },
        DeviceActionInput::SetLiquidGlass {
            device_id, value, ..
        } => run_ax_settings(helpers, device_id, &["set", "liquid-glass", value.as_str()]).await,
        DeviceActionInput::SetColorFilter {
            device_id, value, ..
        } => run_ax_settings(helpers, device_id, &["set", "color-filter", value.as_str()]).await,
        DeviceActionInput::SetLocation {
            device_id,
            latitude,
            longitude,
            ..
        } => {
            if !latitude.is_finite()
                || !longitude.is_finite()
                || !(-90.0..=90.0).contains(latitude)
                || !(-180.0..=180.0).contains(longitude)
            {
                return Err(DeviceError::invalid_input(
                    "Latitude must be in [-90, 90] and longitude in [-180, 180].",
                ));
            }
            let coords = format!("{latitude},{longitude}");
            run_simctl(device_id, &["location", "set", &coords], "location").await
        }
        DeviceActionInput::ClearLocation { device_id, .. } => {
            run_simctl(device_id, &["location", "clear"], "location").await
        }
        DeviceActionInput::SetPermission {
            device_id,
            app_id,
            permission,
            decision,
            ..
        } => {
            validate_app_id(app_id)?;
            if *permission == DevicePermission::Notifications {
                return run_serve_sim_permissions(helpers, node_path, device_id, app_id, *decision)
                    .await;
            }
            run_simctl(
                device_id,
                &["privacy", decision.as_str(), permission.as_str(), app_id],
                "permission",
            )
            .await
        }
        DeviceActionInput::OpenUrl { device_id, url, .. } => {
            validate_open_url(url)?;
            run_simctl(device_id, &["openurl", url], "open url").await
        }
        DeviceActionInput::LaunchApp {
            device_id, app_id, ..
        } => {
            validate_app_id(app_id)?;
            run_simctl(device_id, &["launch", app_id], "launch").await
        }
        DeviceActionInput::TerminateApp {
            device_id, app_id, ..
        } => {
            validate_app_id(app_id)?;
            run_simctl(device_id, &["terminate", app_id], "terminate").await
        }
        DeviceActionInput::SendPush {
            device_id,
            app_id,
            payload,
            ..
        } => {
            validate_app_id(app_id)?;
            let body_obj = match payload {
                Value::String(text) => json!({ "aps": { "alert": text } }),
                Value::Object(_) => payload.clone(),
                _ => {
                    return Err(DeviceError::operation_failed(
                        "push",
                        "invalid_payload",
                        "Push payload must be a string or JSON object.",
                        false,
                    ));
                }
            };
            let encoded = serde_json::to_vec(&body_obj).map_err(|err| {
                DeviceError::operation_failed(
                    "push",
                    "invalid_payload",
                    format!("Could not encode push payload: {err}"),
                    false,
                )
            })?;
            let output = run_direct_command(
                "xcrun",
                &["simctl", "push", device_id, app_id, "-"],
                Some(&encoded),
                ACTION_TIMEOUT,
            )
            .await
            .map_err(|err| DeviceError::operation_failed("push", "command_failed", err, true))?;
            check_command_ok("push", output)
        }
        // Simulator.app's Device > Shake posts this Darwin notification inside the simulator.
        DeviceActionInput::Shake { device_id, .. } => {
            run_simctl(
                device_id,
                &[
                    "spawn",
                    "notifyutil",
                    "-p",
                    "com.apple.UIKit.SimulatorShake",
                ],
                "shake",
            )
            .await
        }
        DeviceActionInput::SetOrientation { .. } => Err(DeviceError::action_unavailable(
            input.action_type(),
            DevicePlatform::Ios,
            "unsupported",
        )),
    }
}

async fn run_simctl(udid: &str, args: &[&str], operation: &str) -> Result<(), DeviceError> {
    let mut full = Vec::with_capacity(args.len() + 2);
    full.push("simctl");
    if let Some((first, rest)) = args.split_first() {
        full.push(*first);
        full.push(udid);
        full.extend_from_slice(rest);
    }
    let output = run_direct_command("xcrun", &full, None, ACTION_TIMEOUT)
        .await
        .map_err(|err| DeviceError::operation_failed(operation, "command_failed", err, true))?;
    check_command_ok(operation, output)
}

async fn run_ax_settings(
    helpers: &DeviceHelperPaths,
    udid: &str,
    args: &[&str],
) -> Result<(), DeviceError> {
    let Some(ref helper) = helpers.serve_sim_ax_settings else {
        return Err(DeviceError::action_unavailable(
            "accessibility",
            DevicePlatform::Ios,
            "helper_missing",
        ));
    };
    let helper_str = helper.to_string_lossy();
    let mut full = vec!["simctl", "spawn", udid, helper_str.as_ref()];
    full.extend_from_slice(args);
    let output = run_direct_command("xcrun", &full, None, ACTION_TIMEOUT)
        .await
        .map_err(|err| {
            DeviceError::operation_failed("accessibility", "command_failed", err, true)
        })?;
    check_command_ok("accessibility", output)
}

async fn run_serve_sim_permissions(
    helpers: &DeviceHelperPaths,
    node_path: Option<&Path>,
    udid: &str,
    app_id: &str,
    decision: DevicePermissionDecision,
) -> Result<(), DeviceError> {
    let Some(ref cli) = helpers.serve_sim_cli else {
        return Err(DeviceError::action_unavailable(
            "permission",
            DevicePlatform::Ios,
            "helper_missing",
        ));
    };
    let node_str = node_path
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "node".to_owned());
    let cli_str = cli.to_string_lossy();
    let output = run_direct_command(
        &node_str,
        &[
            cli_str.as_ref(),
            "permissions",
            decision.as_str(),
            "notifications",
            app_id,
            "-d",
            udid,
        ],
        None,
        ACTION_TIMEOUT,
    )
    .await
    .map_err(|err| DeviceError::operation_failed("permission", "command_failed", err, true))?;
    check_command_ok("permission", output)
}

pub(crate) fn check_command_ok(
    operation: &str,
    output: std::process::Output,
) -> Result<(), DeviceError> {
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let suffix = output
        .status
        .code()
        .map_or_else(String::new, |c| format!(" (exit code {c})"));
    let detail = stderr.trim();
    let message = if detail.is_empty() {
        format!("Device {operation} failed: The device command failed{suffix}.")
    } else {
        format!(
            "Device {operation} failed{suffix}: {}",
            bound_diagnostics(detail)
        )
    };
    Err(DeviceError::operation_failed(
        operation,
        "command_failed",
        message,
        true,
    ))
}

pub(crate) async fn run_direct_command(
    program: &str,
    args: &[&str],
    stdin_bytes: Option<&[u8]>,
    timeout: Duration,
) -> Result<std::process::Output, String> {
    run_direct_command_with(
        program,
        args,
        stdin_bytes,
        timeout,
        device_host_env_overrides_os(),
    )
    .await
}

async fn run_direct_command_with(
    program: &str,
    args: &[&str],
    stdin_bytes: Option<&[u8]>,
    timeout: Duration,
    overrides: Vec<(std::ffi::OsString, std::ffi::OsString)>,
) -> Result<std::process::Output, String> {
    let (found, mut cmd) = direct_command(program, args, overrides).await?;
    cmd.stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if stdin_bytes.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .kill_on_drop(true);
    let has_input = stdin_bytes.is_some();
    let started = goat2_host_kit::fenced_start::spawn_found(found, &mut cmd, has_input).await;
    let mut child = started.map_err(|err| format!("Failed to spawn {program}: {err}"))?;
    if let Some(bytes) = stdin_bytes
        && let Some(mut stdin) = child.stdin.take()
    {
        let _ = stdin.write_all(bytes).await;
        drop(stdin);
    }
    tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .map_err(|_| format!("{program} timed out after {} seconds", timeout.as_secs()))?
        .map_err(|err| format!("Failed awaiting {program}: {err}"))
}

/// `program` with the environment of this host's device tools, and how it starts. The caller sets its streams.
async fn direct_command(
    program: &str,
    args: &[&str],
    overrides: Vec<(std::ffi::OsString, std::ffi::OsString)>,
) -> Result<(FoundProgram, Command), String> {
    // The overrides set PATH whenever an Android SDK is found. With a changed PATH std forks for a
    // bare name such as `xcrun` or `adb`, so the name is resolved against the child's PATH first
    // (goat2_engine_api::path_env::resolve_program).
    let child_path = overrides
        .iter()
        .find(|(key, _)| key == "PATH")
        .map(|(_, value)| value.clone())
        .or_else(|| std::env::var_os("PATH"));
    let resolved = goat2_engine_api::path_env::resolve_program(
        std::path::Path::new(program),
        child_path.as_deref(),
        None,
    )
    .map_err(|err| format!("Failed to spawn {program}: {err}"))?;
    let found = goat2_host_kit::fenced_start::find_tool(&resolved)
        .await
        .map_err(|err| format!("Failed to spawn {program}: {err}"))?;
    let mut cmd = Command::new(&found.path);
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    cmd.no_console_window();
    cmd.args(args).envs(overrides);
    Ok((found, cmd))
}

#[cfg_attr(not(feature = "native-rust-ios"), allow(dead_code))]
fn empty(mut stream: impl tokio::io::AsyncRead + Send + Unpin + 'static) {
    tokio::spawn(async move { tokio::io::copy(&mut stream, &mut tokio::io::sink()).await });
}

/// Starts `program` and returns while it runs, with one of its streams to read. It ends with the
/// returned child.
#[cfg_attr(not(feature = "native-rust-ios"), allow(dead_code))]
pub(crate) async fn direct_child(
    program: &str,
    args: &[&str],
    read_stdout: bool,
) -> Result<tokio::process::Child, String> {
    let (found, mut cmd) = direct_command(program, args, device_host_env_overrides_os()).await?;
    let (stdout, stderr) = if read_stdout {
        (Stdio::piped(), Stdio::null())
    } else {
        (Stdio::null(), Stdio::piped())
    };
    cmd.stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr)
        .kill_on_drop(true);
    let started = goat2_host_kit::fenced_start::spawn_found(found, &mut cmd, false).await;
    let mut child = started.map_err(|err| format!("Failed to spawn {program}: {err}"))?;
    // Behind the Vault fence both are pipes. The other one is emptied, so that the program never waits for a reader.
    if read_stdout {
        if let Some(stderr) = child.stderr.take() {
            empty(stderr);
        }
    } else if let Some(stdout) = child.stdout.take() {
        empty(stdout);
    }
    Ok(child)
}

#[cfg(all(test, unix))]
mod no_fork_tests {
    use std::cell::Cell;
    use std::time::Duration;

    thread_local! {
        static FORKS: Cell<usize> = const { Cell::new(0) };
    }

    unsafe extern "C" fn count_fork() {
        FORKS.with(|forks| forks.set(forks.get() + 1));
    }

    /// Forks made by the calling thread so far: `fork` runs `pthread_atfork` prepare handlers
    /// in the forking thread, `posix_spawn` never does.
    fn forks_on_this_thread() -> usize {
        static REGISTER: std::sync::Once = std::sync::Once::new();
        REGISTER.call_once(|| {
            // SAFETY: the handler only bumps a const-initialized thread-local counter.
            assert_eq!(
                unsafe { libc::pthread_atfork(Some(count_fork), None, None) },
                0
            );
        });
        FORKS.with(Cell::get)
    }

    /// With an Android SDK the overrides set PATH, and `xcrun` / `adb` are bare names: std
    /// would fork for them (macOS `_notify_fork_child`, backlog P1 "pre_exec forces fork+exec").
    /// Before the name was resolved this spawn forked once.
    #[tokio::test]
    async fn a_bare_tool_with_a_path_override_starts_without_fork() {
        let overrides = vec![("PATH".into(), "/goat2-no-fork-test:/bin:/usr/bin".into())];
        let before = forks_on_this_thread();
        let output = super::run_direct_command_with(
            "sh",
            &["-c", "printf ok"],
            None,
            Duration::from_secs(10),
            overrides,
        )
        .await
        .unwrap();
        assert_eq!(
            forks_on_this_thread(),
            before,
            "the device tool spawn forked"
        );
        assert!(output.status.success());
        assert_eq!(output.stdout, b"ok");

        let missing = super::run_direct_command_with(
            "goat2-no-such-device-tool",
            &[],
            None,
            Duration::from_secs(10),
            vec![("PATH".into(), "/goat2-no-fork-test:/bin".into())],
        )
        .await
        .unwrap_err();
        assert_eq!(forks_on_this_thread(), before, "a missing tool forked");
        assert!(
            missing.contains("No such file or directory"),
            "unexpected error: {missing}"
        );
    }
}

#[cfg(test)]
mod phone_guard_tests {
    use super::*;

    #[test]
    fn open_url_accepts_absolute_web_links() {
        for raw in [
            "https://example.org",
            "hTtP://localhost:8080/a%20b?x=1&y=2",
            "HTTPS://[::1]:443/path/@name?email=a@b.example#part",
            "https://예시.한국/검색?q=한글",
        ] {
            assert!(validate_open_url(raw).is_ok(), "{raw}");
        }
        assert!(validate_open_url(&format!("https://a/{}", "a".repeat(4086))).is_ok());
    }

    #[test]
    fn open_url_rejects_non_web_schemes_and_ambiguous_input_without_echoing_it() {
        let mut accepted = Vec::new();
        for raw in [
            "intent://example",
            "android-app://example",
            "file:///example",
            "javascript:void(0)",
            "data:text/plain,example",
            "tel:123",
            "sms:123",
            "content://example",
            "vbscript:example",
            "ftp://example",
            "mailto:a@example.org",
            "InTeNt://example",
            "JaVaScRiPt:void(0)",
            "custom://example",
            "",
            "//example.org",
            "http:example.org",
            "https:/example.org",
            "https:///example.org",
            "https://?q=x",
            "https://#example",
            "https://:443",
            "https://example.org:99999",
            "https://example.org:",
            "https://[bad]",
            " https://example.org",
            "https://example.org ",
            "http s://example.org",
            "https://example.org/a b",
            "https://example.org/\u{00a0}",
            "https://example.org/\u{85}",
            "https://example.org/\r\nx",
            "https://example.org/\0",
            "htt\tps://example.org",
            "https://example.org/%0d%0A",
            "https://example.org/?a=%09",
            "https://user:private@example.org",
            "http://user@example.org",
            "https://@example.org",
            "https://:@example.org",
            "https://a%40b@example.org",
            "https://a%40example.org",
            "https://example.org\\@other.org",
            "https:\\\\example.org",
            &format!("https://a/{}", "a".repeat(4087)),
        ] {
            match validate_open_url(raw) {
                Ok(()) => accepted.push(raw.to_owned()),
                Err(err) => {
                    assert_eq!(err.code, "invalid_input");
                    assert!(!err.retryable);
                    assert!(!err.message.contains("private"));
                    if !err.message.contains("https://") {
                        accepted.push("missing web URL guidance".into());
                    }
                }
            }
        }
        assert!(accepted.is_empty(), "incorrect URL results: {accepted:?}");
    }
}
