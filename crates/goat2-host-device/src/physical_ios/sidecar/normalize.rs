//! Input key, modifier, button, edge-gesture, and stream-format normalization for the physical iOS
//! sidecar bridge.

use super::super::{PhysicalInputCommand, PhysicalIosError, normalize_physical_button_name};

fn compact_token(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| !matches!(c, ' ' | '\t' | '\n' | '\r' | '_' | '-'))
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Normalize DOM `KeyboardEvent.key` names and common aliases to canonical bridge key tokens.
pub fn normalize_hid_key(raw: &str) -> String {
    match raw {
        " " => return "space".to_owned(),
        "\r" | "\n" => return "enter".to_owned(),
        "\t" => return "tab".to_owned(),
        _ => {}
    }
    if raw.chars().count() == 1 {
        return raw.to_owned();
    }
    let compact = compact_token(raw);
    match compact.as_str() {
        "enter" | "return" | "numpadenter" => "enter".to_owned(),
        "escape" | "esc" => "escape".to_owned(),
        "backspace" | "bs" => "backspace".to_owned(),
        "tab" => "tab".to_owned(),
        "space" | "spacebar" => "space".to_owned(),
        "up" | "arrowup" => "up".to_owned(),
        "down" | "arrowdown" => "down".to_owned(),
        "left" | "arrowleft" => "left".to_owned(),
        "right" | "arrowright" => "right".to_owned(),
        "delete" | "del" | "forwarddelete" => "delete".to_owned(),
        "insert" | "ins" => "insert".to_owned(),
        "home" => "home".to_owned(),
        "end" => "end".to_owned(),
        "pageup" | "pgup" => "pageup".to_owned(),
        "pagedown" | "pgdn" => "pagedown".to_owned(),
        "capslock" => "capslock".to_owned(),
        "volumeup" | "audiovolumeup" => "volume-up".to_owned(),
        "volumedown" | "audiovolumedown" => "volume-down".to_owned(),
        "mute" | "volumemute" | "audiovolumemute" => "mute".to_owned(),
        "lock" | "power" | "sleep" | "lockscreen" => "lock".to_owned(),
        "siri" => "siri".to_owned(),
        "f1" | "f2" | "f3" | "f4" | "f5" | "f6" | "f7" | "f8" | "f9" | "f10" | "f11" | "f12" => {
            compact
        }
        _ => raw.trim().to_owned(),
    }
}

/// Normalize DOM keyboard modifier names to canonical sidecar tokens.
pub fn normalize_hid_modifier(raw: &str) -> String {
    match compact_token(raw).as_str() {
        "shift" | "shiftleft" | "shiftright" => "shift".to_owned(),
        "ctrl" | "control" | "controlleft" | "controlright" => "ctrl".to_owned(),
        "alt" | "altleft" | "altright" | "option" | "opt" => "alt".to_owned(),
        "command" | "cmd" | "meta" | "metaleft" | "metaright" | "os" | "super" => {
            "command".to_owned()
        }
        _ => raw.trim().to_ascii_lowercase(),
    }
}

/// Normalize DOM/camelCase hardware and iOS edge-gesture button names to canonical tokens.
pub fn normalize_hardware_button(raw: &str) -> Option<&'static str> {
    normalize_physical_button_name(raw)
}

/// Canonicalize `KeyPress` and `Button` tokens before forwarding to the sidecar.
pub fn normalize_physical_input_command(command: PhysicalInputCommand) -> PhysicalInputCommand {
    match command {
        PhysicalInputCommand::KeyPress { key, modifiers } => PhysicalInputCommand::KeyPress {
            key: normalize_hid_key(&key),
            modifiers: modifiers
                .iter()
                .map(|m| normalize_hid_modifier(m))
                .collect(),
        },
        PhysicalInputCommand::Button { name } => PhysicalInputCommand::Button {
            name: normalize_hardware_button(&name)
                .map(str::to_owned)
                .unwrap_or_else(|| name.trim().to_ascii_lowercase()),
        },
        other => other,
    }
}

/// Canonicalize an input command and expand iOS edge-gesture button aliases into swipes for the
/// Python sidecar bridge.
pub(super) fn normalize_sidecar_input_command(
    command: PhysicalInputCommand,
) -> PhysicalInputCommand {
    match normalize_physical_input_command(command) {
        PhysicalInputCommand::Button { name } if name == "app-switcher" => {
            PhysicalInputCommand::Swipe {
                x1: 0.5,
                y1: 0.98,
                x2: 0.5,
                y2: 0.55,
                duration_ms: 400,
            }
        }
        PhysicalInputCommand::Button { name } if name == "control-center" => {
            PhysicalInputCommand::Swipe {
                x1: 0.88,
                y1: 0.02,
                x2: 0.88,
                y2: 0.35,
                duration_ms: 220,
            }
        }
        PhysicalInputCommand::Button { name } if name == "notification-center" => {
            PhysicalInputCommand::Swipe {
                x1: 0.35,
                y1: 0.02,
                x2: 0.35,
                y2: 0.45,
                duration_ms: 250,
            }
        }
        other => other,
    }
}

/// Validate and normalize the sidecar `/stream.hevc` wire format query parameter.
pub fn normalize_stream_format(raw: Option<&str>) -> Result<&'static str, PhysicalIosError> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok("hvcc"),
        Some(value) if value.eq_ignore_ascii_case("hvcc") => Ok("hvcc"),
        Some(value) if value.eq_ignore_ascii_case("annexb") => Ok("annexb"),
        Some(value) if value.eq_ignore_ascii_case("mjpeg") => Ok("mjpeg"),
        Some(_) => Err(PhysicalIosError::InvalidInput(
            "Unsupported stream format".into(),
        )),
    }
}
