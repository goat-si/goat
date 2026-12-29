//! Android actions and settings, ported from GOAT 1 DeviceActions.ts.
use super::actions::{
    ACTION_TIMEOUT, check_command_ok, run_direct_command, validate_app_id, validate_open_url,
};
use super::operations::is_android_emulator_serial;
use super::{
    DeviceActionInput, DeviceAppearance, DeviceError, DeviceForegroundApp, DeviceOrientation,
    DevicePermission, DevicePermissionDecision, DevicePlatform, DeviceSettings, DeviceTextSize,
    DeviceToggleSetting,
};
use regex::Regex;
use std::sync::LazyLock;

pub(crate) fn android_shell_word(value: &str) -> String {
    if !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_@%+=:,./-".contains(&b))
    {
        value.to_owned()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}
fn is_landscape_native(size: &str) -> bool {
    static RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"size: (\d+)x(\d+)").ok());
    RE.as_ref()
        .and_then(|re| re.captures_iter(size).last())
        .and_then(|c| Some((c[1].parse::<u64>().ok()?, c[2].parse::<u64>().ok()?)))
        .is_some_and(|(w, h)| w > h)
}
fn landscape_rotation(o: DeviceOrientation) -> DeviceOrientation {
    match o {
        DeviceOrientation::Portrait => DeviceOrientation::LandscapeRight,
        DeviceOrientation::LandscapeLeft => DeviceOrientation::Portrait,
        DeviceOrientation::PortraitUpsideDown => DeviceOrientation::LandscapeLeft,
        DeviceOrientation::LandscapeRight => DeviceOrientation::PortraitUpsideDown,
    }
}
fn gravity_for(o: DeviceOrientation) -> &'static str {
    match o {
        DeviceOrientation::Portrait => "0:9.81:0",
        DeviceOrientation::LandscapeLeft => "9.81:0:0",
        DeviceOrientation::PortraitUpsideDown => "0:-9.81:0",
        DeviceOrientation::LandscapeRight => "-9.81:0:0",
    }
}
fn rotation_code(o: DeviceOrientation) -> &'static str {
    match o {
        DeviceOrientation::Portrait => "0",
        DeviceOrientation::LandscapeLeft => "1",
        DeviceOrientation::PortraitUpsideDown => "2",
        DeviceOrientation::LandscapeRight => "3",
    }
}
fn text_size_to_android(s: DeviceTextSize) -> &'static str {
    match s {
        DeviceTextSize::Small => "0.85",
        DeviceTextSize::Default => "1.0",
        DeviceTextSize::Large => "1.15",
        DeviceTextSize::ExtraLarge => "1.3",
    }
}
fn text_size_from_android(s: f64) -> DeviceTextSize {
    if s <= 0.9 {
        DeviceTextSize::Small
    } else if s >= 1.25 {
        DeviceTextSize::ExtraLarge
    } else if s >= 1.1 {
        DeviceTextSize::Large
    } else {
        DeviceTextSize::Default
    }
}
fn android_permissions(p: DevicePermission) -> Option<&'static [&'static str]> {
    Some(match p {
        DevicePermission::Camera => &["android.permission.CAMERA"],
        DevicePermission::Microphone => &["android.permission.RECORD_AUDIO"],
        DevicePermission::Photos => &[
            "android.permission.READ_MEDIA_IMAGES",
            "android.permission.READ_EXTERNAL_STORAGE",
        ],
        DevicePermission::Contacts => &[
            "android.permission.READ_CONTACTS",
            "android.permission.WRITE_CONTACTS",
        ],
        DevicePermission::Calendar => &[
            "android.permission.READ_CALENDAR",
            "android.permission.WRITE_CALENDAR",
        ],
        DevicePermission::Location => &[
            "android.permission.ACCESS_FINE_LOCATION",
            "android.permission.ACCESS_COARSE_LOCATION",
        ],
        DevicePermission::Notifications => &["android.permission.POST_NOTIFICATIONS"],
        DevicePermission::Motion => &["android.permission.ACTIVITY_RECOGNITION"],
        DevicePermission::Reminders | DevicePermission::MediaLibrary | DevicePermission::FaceId => {
            return None;
        }
    })
}
fn unsupported(op: &str) -> DeviceError {
    DeviceError::action_unavailable(op, DevicePlatform::Android, "unsupported")
}
async fn adb(serial: &str, args: &[&str], op: &str) -> Result<std::process::Output, DeviceError> {
    let mut full = vec!["-s", serial];
    full.extend_from_slice(args);
    run_direct_command("adb", &full, None, ACTION_TIMEOUT)
        .await
        .map_err(|e| DeviceError::operation_failed(op, "command_failed", e, true))
}
async fn shell_output(
    serial: &str,
    args: &[&str],
    op: &str,
) -> Result<std::process::Output, DeviceError> {
    let words: Vec<String> = args.iter().map(|s| android_shell_word(s)).collect();
    let mut full = vec!["shell"];
    full.extend(words.iter().map(String::as_str));
    adb(serial, &full, op).await
}
async fn shell(serial: &str, args: &[&str], op: &str) -> Result<(), DeviceError> {
    let output = shell_output(serial, args, op).await?;
    let reported = android_reported_error(
        &String::from_utf8_lossy(&output.stdout),
        &String::from_utf8_lossy(&output.stderr),
    );
    check_command_ok(op, output)?;
    match reported {
        Some(line) => Err(DeviceError::operation_failed(
            op,
            "command_failed",
            format!("Device {op} failed: {line}"),
            false,
        )),
        None => Ok(()),
    }
}
/// The line where an Android shell command reports it failed while exiting 0: `am start` prints
/// "Error: Activity not started ...", `monkey` "** No activities found to run, monkey aborted.",
/// `cmd` services "Exception occurred while executing ...". Old adb also drops every exit code.
pub(crate) fn android_reported_error(stdout: &str, stderr: &str) -> Option<String> {
    stdout
        .lines()
        .chain(stderr.lines())
        .map(str::trim)
        .find(|line| {
            line.starts_with("Error:")
                || line.starts_with("Error type ")
                || line.starts_with("Exception occurred while executing")
                || line.starts_with("Security exception:")
                || (line.starts_with("** ") && line.to_ascii_lowercase().contains("monkey aborted"))
        })
        .map(super::operations::bound_diagnostics)
}
pub(crate) async fn read_shell(serial: &str, args: &[&str]) -> Option<String> {
    let out = shell_output(serial, args, "read").await.ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}
/// The device screen as PNG from `adb exec-out screencap -p`, run as the adb shell user: Android
/// blanks every `FLAG_SECURE` layer in such a capture.
pub(crate) async fn screencap_png_result(serial: &str) -> Result<Vec<u8>, DeviceError> {
    super::operations::validate_udid(serial)?;
    let out = adb(serial, &["exec-out", "screencap", "-p"], "screenshot").await?;
    if !out.status.success() {
        let stderr =
            super::operations::bound_diagnostics(String::from_utf8_lossy(&out.stderr).trim());
        let detail = if stderr.is_empty() {
            format!(
                "adb exec-out screencap -p failed (exit {:?})",
                out.status.code()
            )
        } else {
            format!(
                "adb exec-out screencap -p failed (exit {:?}): {stderr}",
                out.status.code()
            )
        };
        return Err(DeviceError::operation_failed(
            "screenshot",
            "command_failed",
            detail,
            true,
        ));
    }
    Ok(out.stdout)
}

/// The device screen as PNG from `adb exec-out screencap -p`, returning `None` on error.
pub(crate) async fn screencap_png(serial: &str) -> Option<Vec<u8>> {
    screencap_png_result(serial).await.ok()
}

pub(crate) async fn run_android_action(input: &DeviceActionInput) -> Result<(), DeviceError> {
    let serial = input.device_id();
    match input {
        DeviceActionInput::SetAppearance { value, .. } => {
            shell(
                serial,
                &[
                    "cmd",
                    "uimode",
                    "night",
                    if *value == DeviceAppearance::Dark {
                        "yes"
                    } else {
                        "no"
                    },
                ],
                "appearance",
            )
            .await
        }
        DeviceActionInput::SetTextSize { value, .. } => {
            shell(
                serial,
                &[
                    "settings",
                    "put",
                    "system",
                    "font_scale",
                    text_size_to_android(*value),
                ],
                "text size",
            )
            .await
        }
        DeviceActionInput::SetToggle { setting, value, .. } => match setting {
            DeviceToggleSetting::NetworkEnabled => {
                let state = if *value { "enable" } else { "disable" };
                shell(serial, &["svc", "wifi", state], "network").await?;
                shell(serial, &["svc", "data", state], "network").await
            }
            DeviceToggleSetting::ReduceMotion => {
                let scale = if *value { "0" } else { "1" };
                for key in [
                    "animator_duration_scale",
                    "transition_animation_scale",
                    "window_animation_scale",
                ] {
                    shell(
                        serial,
                        &["settings", "put", "global", key, scale],
                        "reduce motion",
                    )
                    .await?;
                }
                Ok(())
            }
            _ => Err(unsupported("setToggle")),
        },
        DeviceActionInput::SetOrientation { value, .. } => {
            let wm = read_shell(serial, &["wm", "size"]).await;
            let rotation = if wm.as_deref().is_some_and(is_landscape_native) {
                landscape_rotation(*value)
            } else {
                *value
            };
            if is_android_emulator_serial(serial) {
                shell(
                    serial,
                    &["settings", "put", "system", "accelerometer_rotation", "1"],
                    "orientation",
                )
                .await?;
                shell(
                    serial,
                    &["cmd", "window", "user-rotation", "free"],
                    "orientation",
                )
                .await?;
                check_command_ok(
                    "orientation",
                    adb(
                        serial,
                        &[
                            "emu",
                            "sensor",
                            "set",
                            "acceleration",
                            gravity_for(rotation),
                        ],
                        "orientation",
                    )
                    .await?,
                )
            } else {
                shell(
                    serial,
                    &[
                        "cmd",
                        "window",
                        "user-rotation",
                        "lock",
                        rotation_code(rotation),
                    ],
                    "orientation",
                )
                .await
            }
        }
        DeviceActionInput::SetLocation {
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
            if !is_android_emulator_serial(serial) {
                return Err(unsupported("setLocation"));
            }
            check_command_ok(
                "location",
                adb(
                    serial,
                    &[
                        "emu",
                        "geo",
                        "fix",
                        &longitude.to_string(),
                        &latitude.to_string(),
                    ],
                    "location",
                )
                .await?,
            )
        }
        DeviceActionInput::ClearLocation { .. } => {
            if is_android_emulator_serial(serial) {
                Ok(())
            } else {
                Err(unsupported("clearLocation"))
            }
        }
        DeviceActionInput::SetPermission {
            app_id,
            permission,
            decision,
            ..
        } => {
            validate_app_id(app_id)?;
            let permissions =
                android_permissions(*permission).ok_or_else(|| unsupported("permission"))?;
            let verb = match decision {
                DevicePermissionDecision::Grant => "grant",
                DevicePermissionDecision::Revoke => "revoke",
                DevicePermissionDecision::Reset => return Err(unsupported("permission")),
            };
            let mut first_error = None;
            let mut succeeded = false;
            for p in permissions {
                match shell(serial, &["pm", verb, app_id, p], "permission").await {
                    Ok(()) => succeeded = true,
                    Err(e) => {
                        if first_error.is_none() {
                            first_error = Some(e)
                        }
                    }
                }
            }
            if succeeded {
                Ok(())
            } else {
                let Some(error) = first_error else {
                    return Err(unsupported("permission command failed without an error"));
                };
                Err(error)
            }
        }
        DeviceActionInput::OpenUrl { url, .. } => {
            validate_open_url(url)?;
            shell(
                serial,
                &["am", "start", "-a", "android.intent.action.VIEW", "-d", url],
                "open url",
            )
            .await
        }
        DeviceActionInput::LaunchApp { app_id, .. } => {
            validate_app_id(app_id)?;
            shell(
                serial,
                &[
                    "monkey",
                    "-p",
                    app_id,
                    "-c",
                    "android.intent.category.LAUNCHER",
                    "1",
                ],
                "launch",
            )
            .await
        }
        DeviceActionInput::TerminateApp { app_id, .. } => {
            validate_app_id(app_id)?;
            shell(serial, &["am", "force-stop", app_id], "terminate").await
        }
        DeviceActionInput::SetLiquidGlass { .. }
        | DeviceActionInput::SetColorFilter { .. }
        | DeviceActionInput::SendPush { .. } => Err(unsupported(input.action_type())),
        DeviceActionInput::Shake { .. } => shake_emulator(serial).await,
    }
}

/// Accelerometer spikes (m/s², `x:y:z`) that Android's shake detectors read as one shake.
const SHAKE_PULSES: [&str; 6] = [
    "15:9.8:0",
    "-15:9.8:0",
    "15:9.8:0",
    "-15:9.8:0",
    "15:9.8:0",
    "-15:9.8:0",
];
const SHAKE_PULSE_GAP: std::time::Duration = std::time::Duration::from_millis(80);

/// Reads the emulator console's `sensor get acceleration` reply as an `x:y:z` value to restore.
fn parse_emu_acceleration(reply: &str) -> Option<String> {
    static RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(r"acceleration\s*[=:]\s*(-?[0-9.]+):(-?[0-9.]+):(-?[0-9.]+)").ok()
    });
    let caps = RE.as_ref()?.captures(reply)?;
    let axes: Vec<f64> = (1..=3)
        .map(|i| caps[i].parse::<f64>().ok().filter(|v| v.is_finite()))
        .collect::<Option<_>>()?;
    Some(format!("{}:{}:{}", axes[0], axes[1], axes[2]))
}

/// Shakes an emulator through its console accelerometer and puts the reading it had back, so the
/// emulator's orientation is unchanged. A physical device has no console sensor: unsupported.
async fn shake_emulator(serial: &str) -> Result<(), DeviceError> {
    if !is_android_emulator_serial(serial) {
        return Err(unsupported("shake"));
    }
    let current = adb(serial, &["emu", "sensor", "get", "acceleration"], "shake").await?;
    let reply = String::from_utf8_lossy(&current.stdout).into_owned();
    check_command_ok("shake", current)?;
    let Some(restore) = parse_emu_acceleration(&reply) else {
        return Err(DeviceError::operation_failed(
            "shake",
            "sensor_unreadable",
            "Device shake failed: the emulator did not report its accelerometer, so nothing was sent.",
            true,
        ));
    };
    // The pulses and the restore run on their own task: a caller that gives up mid-shake cannot
    // stop the restore, so the emulator is never left tilted.
    let serial = serial.to_owned();
    tokio::spawn(async move {
        let set = |value: String| {
            let serial = serial.clone();
            async move {
                let args = ["emu", "sensor", "set", "acceleration", value.as_str()];
                check_command_ok("shake", adb(&serial, &args, "shake").await?)
            }
        };
        let mut shaken = Ok(());
        for pulse in SHAKE_PULSES {
            shaken = set(pulse.to_owned()).await;
            if shaken.is_err() {
                break;
            }
            tokio::time::sleep(SHAKE_PULSE_GAP).await;
        }
        // Restore even after a failed pulse: a stuck spike would leave the emulator tilted.
        let restored = set(restore).await;
        shaken.and(restored)
    })
    .await
    .unwrap_or_else(|_| {
        Err(DeviceError::operation_failed(
            "shake",
            "command_failed",
            "Device shake failed: the shake task stopped before it finished.",
            true,
        ))
    })
}
pub(crate) fn parse_foreground_app(raw: &str) -> Option<DeviceForegroundApp> {
    static RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(r"m(?:CurrentFocus|FocusedApp)=\w+\{[^ ]+ u\d+ ([^/ ]+)/").ok()
    });
    Some(DeviceForegroundApp {
        id: RE.as_ref()?.captures(raw)?.get(1)?.as_str().to_owned(),
        name: None,
        version: None,
    })
}
/// Every app in a list of windows, by the window's name and by its owner:
/// "Window #1 Window{ab12 u0 com.example/.Main}:" and "... package=com.example ...".
fn parse_visible_apps(windows: &str) -> impl Iterator<Item = &str> {
    windows.lines().flat_map(|line| {
        let entry = line.trim_start().strip_prefix("Window #");
        let named = entry
            .and_then(|entry| entry.split_once("Window{"))
            .and_then(|(_, window)| window.split_whitespace().nth(2))
            .and_then(|name| name.split_once('/'))
            .map(|(app, _)| app);
        let owners = line
            .split_whitespace()
            .filter_map(|word| word.strip_prefix("package="));
        named.into_iter().chain(owners)
    })
}
/// The apps on the screen of a phone: split screen shows two at once. None when the phone does not
/// name the one in focus, or leaves it out of its visible windows.
pub(crate) async fn apps_on_screen(serial: &str) -> Option<Vec<String>> {
    let (all, visible) = tokio::join!(
        read_shell(serial, &["dumpsys", "window"]),
        read_shell(serial, &["dumpsys", "window", "visible"])
    );
    shown_apps(&all?, &visible?)
}
pub(crate) fn shown_apps(all: &str, visible: &str) -> Option<Vec<String>> {
    let front = parse_foreground_app(all)?.id;
    let apps: Vec<String> = parse_visible_apps(visible).map(str::to_owned).collect();
    apps.contains(&front).then_some(apps)
}
/// Whether `dumpsys window` says the lock screen shows. Android versions name it differently.
pub(crate) fn keyguard_shown(all: &str) -> bool {
    [
        "mDreamingLockscreen=true",
        "isKeyguardShowing=true",
        "mKeyguardShowing=true",
    ]
    .iter()
    .any(|sign| all.contains(sign))
}
pub(crate) fn parse_android_detail(
    night: Option<&str>,
    font_scale: Option<&str>,
    animator: Option<&str>,
    wifi: Option<&str>,
    focus: Option<&str>,
) -> (DeviceSettings, Option<DeviceForegroundApp>) {
    let number = |s: Option<&str>| {
        s.and_then(|x| x.trim().parse::<f64>().ok())
            .filter(|x| x.is_finite())
    };
    let appearance = night.and_then(|s| {
        if s.contains("yes") {
            Some(DeviceAppearance::Dark)
        } else if s.contains("no") {
            Some(DeviceAppearance::Light)
        } else {
            None
        }
    });
    let settings = DeviceSettings {
        appearance,
        text_size: number(font_scale).map(text_size_from_android),
        reduce_motion: number(animator).map(|v| v == 0.0),
        network_enabled: wifi.and_then(|v| match v.trim() {
            "1" => Some(true),
            "0" => Some(false),
            _ => None,
        }),
        ..Default::default()
    };
    (settings, focus.and_then(parse_foreground_app))
}
pub(crate) async fn read_android_detail(
    serial: &str,
) -> (DeviceSettings, Option<DeviceForegroundApp>) {
    let (night, font, animator, wifi, focus) = tokio::join!(
        read_shell(serial, &["cmd", "uimode", "night"]),
        read_shell(serial, &["settings", "get", "system", "font_scale"]),
        read_shell(
            serial,
            &["settings", "get", "global", "animator_duration_scale"]
        ),
        read_shell(serial, &["settings", "get", "global", "wifi_on"]),
        read_shell(serial, &["dumpsys", "window"])
    );
    parse_android_detail(
        night.as_deref(),
        font.as_deref(),
        animator.as_deref(),
        wifi.as_deref(),
        focus.as_deref(),
    )
}

#[cfg(test)]
mod tests {
    use super::super::{DeviceColorFilter, DeviceLiquidGlass};
    use super::*;
    #[test]
    fn both_apps_of_a_split_screen_are_on_the_screen() {
        let windows = "  Window #1 Window{ab12 u0 com.example.notes/com.example.notes.Main}:\n  \
            Window #2 Window{cd34 u10 com.example.diary/.Main}:\n  Window #3 Window{ef56 u0 Bubble}:\n    \
            mOwnerUid=10 showForAllUsers=false package=com.example.chat appop=NONE";
        let focus = |app: &str| format!("  mCurrentFocus=Window{{ab12 u0 {app}/{app}.Main}}");
        assert_eq!(
            shown_apps(&focus("com.example.notes"), windows).unwrap(),
            ["com.example.notes", "com.example.diary", "com.example.chat"]
        );
        // A list without the app in focus is not the list of what is shown.
        assert!(shown_apps(&focus("com.example.other"), windows).is_none());
        assert!(shown_apps(&focus("com.example.notes"), "").is_none());
        let only_focus = focus("com.example.notes");
        assert!(shown_apps(&only_focus, &only_focus).is_none());
        assert!(shown_apps("mCurrentFocus=null", windows).is_none());
    }
    #[test]
    fn android_commands_that_exit_zero_after_failing_are_errors() {
        for (stdout, stderr, expected) in [
            (
                "Starting: Intent { act=android.intent.action.VIEW dat=myapp://x }\nError: Activity not started, unable to resolve Intent { act=android.intent.action.VIEW }\n",
                "",
                "Error: Activity not started, unable to resolve Intent { act=android.intent.action.VIEW }",
            ),
            (
                "Starting: Intent { cmp=com.example/.Main }\r\nError type 3\r\nError: Activity class {com.example/com.example.Main} does not exist.\r\n",
                "",
                "Error type 3",
            ),
            (
                "  bash arg: -p\n** No activities found to run, monkey aborted.\n",
                "",
                "** No activities found to run, monkey aborted.",
            ),
            (
                "** Monkey aborted due to error.\n",
                "",
                "** Monkey aborted due to error.",
            ),
            (
                "",
                "Exception occurred while executing 'night':\njava.lang.IllegalArgumentException: x\n",
                "Exception occurred while executing 'night':",
            ),
            (
                "",
                "Security exception: Permission Denial: starting Intent\n",
                "Security exception: Permission Denial: starting Intent",
            ),
        ] {
            assert_eq!(
                android_reported_error(stdout, stderr).as_deref(),
                Some(expected)
            );
        }
        for (stdout, stderr) in [
            ("", ""),
            ("Night mode: yes\n", ""),
            (
                "Starting: Intent { act=android.intent.action.VIEW dat=https://example.com/... }\n",
                "",
            ),
            (
                "Starting: Intent { cmp=com.example/.Main }\nWarning: Activity not started, intent has been delivered to currently running top-most instance.\n",
                "",
            ),
            (
                "Events injected: 1\n## Network stats: elapsed time=12ms\n",
                "",
            ),
            ("Starting: Intent { dat=myapp://Error: in path }\n", ""),
        ] {
            assert_eq!(
                android_reported_error(stdout, stderr),
                None,
                "{stdout}{stderr}"
            );
        }
    }
    #[test]
    fn reads_the_emulator_acceleration_to_restore_after_a_shake() {
        assert_eq!(
            parse_emu_acceleration("acceleration = 0:9.77622:0.812192\nOK\n").as_deref(),
            Some("0:9.77622:0.812192")
        );
        assert_eq!(
            parse_emu_acceleration("acceleration: -9.8:0:0\r\nOK").as_deref(),
            Some("-9.8:0:0")
        );
        for unreadable in ["", "OK", "KO: unknown sensor", "acceleration = a:b:c"] {
            assert_eq!(parse_emu_acceleration(unreadable), None, "{unreadable}");
        }
    }
    #[test]
    fn quoting_rotation_and_sizes() {
        for (input, expected) in [
            ("abc_@%+=:,./-", "abc_@%+=:,./-"),
            ("", "''"),
            ("https://a/?x=1&y=2", "'https://a/?x=1&y=2'"),
            ("a'b", "'a'\\''b'"),
            ("a\"$; b", "'a\"$; b'"),
        ] {
            assert_eq!(android_shell_word(input), expected);
        }
        assert!(is_landscape_native(
            "Physical size: 100x200\nOverride size: 300x200"
        ));
        assert!(!is_landscape_native(
            "Physical size: 300x200\nOverride size: 100x200"
        ));
        let orientations = [
            DeviceOrientation::Portrait,
            DeviceOrientation::LandscapeLeft,
            DeviceOrientation::PortraitUpsideDown,
            DeviceOrientation::LandscapeRight,
        ];
        let mapped = [
            DeviceOrientation::LandscapeRight,
            DeviceOrientation::Portrait,
            DeviceOrientation::LandscapeLeft,
            DeviceOrientation::PortraitUpsideDown,
        ];
        for (i, o) in orientations.into_iter().enumerate() {
            assert_eq!(landscape_rotation(o), mapped[i]);
            assert_eq!(rotation_code(o), ["0", "1", "2", "3"][i]);
            assert_eq!(
                gravity_for(o),
                ["0:9.81:0", "9.81:0:0", "0:-9.81:0", "-9.81:0:0"][i]
            );
        }
        for (s, want) in [
            (0.9, DeviceTextSize::Small),
            (1.0, DeviceTextSize::Default),
            (1.1, DeviceTextSize::Large),
            (1.25, DeviceTextSize::ExtraLarge),
        ] {
            assert_eq!(text_size_from_android(s), want);
        }
    }
    #[test]
    fn detail_reads_only_valid_values() {
        for prefix in ["mCurrentFocus=Window", "mFocusedApp=ActivityRecord"] {
            let s = format!("{prefix}{{123 u0 com.example/.Main}}");
            assert_eq!(parse_foreground_app(&s).unwrap().id, "com.example");
        }
        assert!(parse_foreground_app("mCurrentFocus=null").is_none());
        let (s, app) = parse_android_detail(
            Some("Night mode: yes"),
            Some("1.15"),
            Some("0.0"),
            Some("1"),
            Some("mCurrentFocus=Window{123 u0 com.example/.Main}"),
        );
        assert_eq!(s.appearance, Some(DeviceAppearance::Dark));
        assert_eq!(s.text_size, Some(DeviceTextSize::Large));
        assert_eq!(s.reduce_motion, Some(true));
        assert_eq!(s.network_enabled, Some(true));
        assert!(app.is_some());
        let (s, _) =
            parse_android_detail(Some("no"), Some("null"), Some("invalid"), Some("0"), None);
        assert_eq!(s.appearance, Some(DeviceAppearance::Light));
        assert_eq!(s.text_size, None);
        assert_eq!(s.reduce_motion, None);
        assert_eq!(s.network_enabled, Some(false));
        assert_eq!(
            parse_android_detail(None, None, None, None, None).0,
            DeviceSettings::default()
        );
    }
    #[tokio::test]
    async fn rejects_unsupported_and_invalid_before_spawning() {
        let physical = "physical".to_owned();
        let emulator = "emulator-5554".to_owned();
        let location = |device_id: String, latitude, longitude| DeviceActionInput::SetLocation {
            host_id: None,
            device_id,
            latitude,
            longitude,
        };
        for input in [
            location(physical.clone(), 0.0, 0.0),
            DeviceActionInput::ClearLocation {
                host_id: None,
                device_id: physical.clone(),
            },
            DeviceActionInput::SetToggle {
                host_id: None,
                device_id: physical.clone(),
                setting: DeviceToggleSetting::IncreaseContrast,
                value: true,
            },
            DeviceActionInput::SetLiquidGlass {
                host_id: None,
                device_id: physical.clone(),
                value: DeviceLiquidGlass::Clear,
            },
            DeviceActionInput::SetColorFilter {
                host_id: None,
                device_id: physical.clone(),
                value: DeviceColorFilter::None,
            },
            DeviceActionInput::Shake {
                host_id: None,
                device_id: physical.clone(),
            },
            DeviceActionInput::SendPush {
                host_id: None,
                device_id: physical.clone(),
                app_id: "com.example".into(),
                payload: serde_json::json!({}),
            },
        ] {
            assert_eq!(
                run_android_action(&input).await.unwrap_err().reason,
                "unsupported"
            );
        }
        for (lat, lon) in [(91.0, 0.0), (0.0, 181.0), (f64::NAN, 0.0), (0.0, f64::NAN)] {
            assert_eq!(
                run_android_action(&location(emulator.clone(), lat, lon))
                    .await
                    .unwrap_err()
                    .code,
                "invalid_input"
            );
        }
        for (permission, decision) in [
            (DevicePermission::FaceId, DevicePermissionDecision::Grant),
            (DevicePermission::Reminders, DevicePermissionDecision::Grant),
            (DevicePermission::Camera, DevicePermissionDecision::Reset),
        ] {
            let input = DeviceActionInput::SetPermission {
                host_id: None,
                device_id: physical.clone(),
                app_id: "com.example".into(),
                permission,
                decision,
            };
            assert_eq!(
                run_android_action(&input).await.unwrap_err().reason,
                "unsupported"
            );
        }
    }
}
