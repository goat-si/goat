//! Do not disturb and the screen reader. A change counts only once the phone reads it back.

use goat2_phone::{PhoneSetting, PhoneToolError, ToolFence};
use serde_json::{Value, json};

use super::super::{DeviceActionInput, DeviceService, DeviceToggleSetting};
use super::refused;
use super::run::{ToolRunner, shell};

const SERVICES: &str = "enabled_accessibility_services";
/// The screen readers phones come with, in full form.
const READERS: [&str; 2] = [
    "com.google.android.marvin.talkback/com.google.android.marvin.talkback.TalkBackService",
    "com.samsung.android.accessibility.talkback/com.samsung.android.marvin.talkback.TalkBackService",
];

/// `com.example/.Reader` names the same service as `com.example/com.example.Reader`.
fn full_name(service: &str) -> String {
    match service.split_once('/') {
        Some((app, class)) if class.starts_with('.') => format!("{app}/{app}{class}"),
        _ => service.to_owned(),
    }
}

/// The services in the order of the phone. A phone without any says nothing or `null`.
fn parse_services(raw: &str) -> Vec<String> {
    raw.trim()
        .split(':')
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "null")
        .map(str::to_owned)
        .collect()
}

fn has(services: &[String], wanted: &str) -> bool {
    services.iter().any(|s| full_name(s) == wanted)
}

async fn services(runner: &dyn ToolRunner, serial: &str) -> Option<Vec<String>> {
    shell(runner, serial, &["settings", "get", "secure", SERVICES])
        .await
        .map(|raw| parse_services(&raw))
}

async fn put_services(runner: &dyn ToolRunner, serial: &str, services: &[String]) -> bool {
    let joined = services.join(":");
    let words: &[&str] = if joined.is_empty() {
        &["settings", "delete", "secure", SERVICES]
    } else {
        &["settings", "put", "secure", SERVICES, &joined]
    };
    shell(runner, serial, words).await.is_some()
}

async fn installed_reader(
    runner: &dyn ToolRunner,
    serial: &str,
) -> Result<&'static str, PhoneToolError> {
    for reader in READERS {
        let app = reader.split('/').next().unwrap_or_default();
        let listed = shell(runner, serial, &["cmd", "package", "list", "packages", app])
            .await
            .ok_or(refused("setting_unavailable"))?;
        if listed
            .lines()
            .any(|line| line.trim().strip_prefix("package:") == Some(app))
        {
            return Ok(reader);
        }
    }
    Err(refused("screen_reader_not_installed"))
}

/// 0 is off. Every other number is a kind of do not disturb.
async fn zen_mode(runner: &dyn ToolRunner, serial: &str) -> Option<u8> {
    let raw = shell(runner, serial, &["settings", "get", "global", "zen_mode"]).await?;
    match raw.trim() {
        "null" => Some(0),
        raw => raw.parse().ok().filter(|mode| *mode <= 3),
    }
}

pub(super) async fn read_android(
    runner: &dyn ToolRunner,
    serial: &str,
    setting: PhoneSetting,
) -> Result<Value, PhoneToolError> {
    let on = match setting {
        PhoneSetting::DoNotDisturb => zen_mode(runner, serial).await.map(|mode| mode != 0),
        PhoneSetting::ScreenReader => services(runner, serial)
            .await
            .map(|now| READERS.iter().any(|reader| has(&now, reader))),
    };
    on.map(|on| json!({ "enabled": on, "changed": false }))
        .ok_or(refused("setting_unavailable"))
}

pub(super) async fn write_android(
    runner: &dyn ToolRunner,
    serial: &str,
    setting: PhoneSetting,
    on: bool,
    fence: &dyn ToolFence,
) -> Result<Value, PhoneToolError> {
    match setting {
        PhoneSetting::DoNotDisturb => write_zen(runner, serial, on, fence).await,
        PhoneSetting::ScreenReader => write_reader(runner, serial, on, fence).await,
    }
}

/// Asked right before the first write. The reads before it take time, and the person may have
/// stopped the computer meanwhile. What follows a write runs to its end.
async fn still_allowed(fence: &dyn ToolFence) -> Result<(), PhoneToolError> {
    if fence.holds().await {
        Ok(())
    } else {
        Err(refused("control_locked"))
    }
}

async fn write_zen(
    runner: &dyn ToolRunner,
    serial: &str,
    on: bool,
    fence: &dyn ToolFence,
) -> Result<Value, PhoneToolError> {
    let before = zen_mode(runner, serial)
        .await
        .ok_or(refused("setting_unavailable"))?;
    if (before != 0) == on {
        return Ok(json!({ "enabled": on, "changed": false }));
    }
    still_allowed(fence).await?;
    // Alarms and the calls the person chose still come through.
    let mode = if on { "priority" } else { "off" };
    // Old versions ignore the command and still say it worked, so only the state counts.
    let _ = shell(runner, serial, &["cmd", "notification", "set_dnd", mode]).await;
    match zen_mode(runner, serial).await {
        Some(after) if (after != 0) == on => Ok(json!({ "enabled": on, "changed": true })),
        Some(_) => Err(refused("setting_not_applied")),
        None => Err(PhoneToolError::unknown("setting_state_unknown")),
    }
}

async fn write_reader(
    runner: &dyn ToolRunner,
    serial: &str,
    on: bool,
    fence: &dyn ToolFence,
) -> Result<Value, PhoneToolError> {
    let reader = installed_reader(runner, serial).await?;
    // Read right before the write: another app may have changed the list since anybody looked.
    let before = services(runner, serial)
        .await
        .ok_or(refused("setting_unavailable"))?;
    if has(&before, reader) == on {
        return Ok(json!({ "enabled": on, "changed": false }));
    }
    let mut wanted = before.clone();
    if on {
        wanted.push(reader.to_owned());
    } else {
        wanted.retain(|s| full_name(s) != reader);
    }
    still_allowed(fence).await?;
    let _ = put_services(runner, serial, &wanted).await;
    if on {
        let on = ["settings", "put", "secure", "accessibility_enabled", "1"];
        let _ = shell(runner, serial, &on).await;
    }
    let Some(after) = services(runner, serial).await else {
        return Err(PhoneToolError::unknown("setting_state_unknown"));
    };
    let kept = before
        .iter()
        .map(|s| full_name(s))
        .filter(|s| s != reader)
        .all(|s| has(&after, &s));
    if !kept {
        // The companion app is such a service too. Losing one would cut the person off from it.
        let restored = put_services(runner, serial, &before).await;
        return Err(if restored {
            refused("setting_not_applied")
        } else {
            PhoneToolError::unknown("setting_state_unknown")
        });
    }
    if has(&after, reader) == on {
        Ok(json!({ "enabled": on, "changed": true }))
    } else {
        Err(refused("setting_not_applied"))
    }
}

pub(super) async fn read_simulator(
    service: &DeviceService,
    udid: &str,
) -> Result<Value, PhoneToolError> {
    let detail = service
        .detail(None, udid)
        .await
        .map_err(|_| refused("setting_unavailable"))?;
    // Without its helper the simulator does not say.
    detail
        .settings
        .voice_over
        .map(|on| json!({ "enabled": on, "changed": false }))
        .ok_or(refused("setting_unavailable"))
}

pub(super) async fn write_simulator(
    service: &DeviceService,
    udid: &str,
    on: bool,
    fence: &dyn ToolFence,
) -> Result<Value, PhoneToolError> {
    let before = read_simulator(service, udid).await?;
    if before["enabled"] == on {
        return Ok(before);
    }
    still_allowed(fence).await?;
    let written = service
        .run_action(DeviceActionInput::SetToggle {
            host_id: None,
            device_id: udid.to_owned(),
            setting: DeviceToggleSetting::VoiceOver,
            value: on,
        })
        .await;
    match written.ok().and_then(|detail| detail.settings.voice_over) {
        Some(now) if now == on => Ok(json!({ "enabled": on, "changed": true })),
        Some(_) => Err(refused("setting_not_applied")),
        None => match read_simulator(service, udid).await {
            Ok(now) if now["enabled"] == on => Ok(json!({ "enabled": on, "changed": true })),
            Ok(_) => Err(refused("setting_not_applied")),
            Err(_) => Err(PhoneToolError::unknown("setting_state_unknown")),
        },
    }
}
