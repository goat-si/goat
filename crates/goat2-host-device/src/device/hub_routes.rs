//! Which hub paths the device hub proxy forwards, and the fixed names it logs them under.

fn serve_sim_helper_rest(path: &str) -> Option<&str> {
    let tail = path.strip_prefix("/vendor/serve-sim/helper/")?;
    let (udid, rest) = tail.split_once('/')?;
    if udid.is_empty() {
        return None;
    }
    Some(rest)
}

pub(super) fn is_allowed_path(path: &str) -> bool {
    matches!(
        path,
        "/api/devices"
            | "/vendor/serve-emu/api"
            | "/vendor/serve-emu/api/devices"
            | "/vendor/serve-emu/api/screenshot"
            | "/vendor/serve-emu/api/stream-mode"
            | "/vendor/serve-emu/api/stream-settings"
            | "/vendor/serve-emu/api/accessibility"
            | "/vendor/serve-emu/api/fold"
            | "/vendor/serve-emu/health"
            | "/vendor/serve-sim/api"
            | "/vendor/serve-sim/api/screenshot"
            | "/vendor/serve-sim/api/event-log"
            | "/vendor/serve-sim/api/event-log/events"
            | "/vendor/serve-sim/appstate"
    ) || matches!(
        serve_sim_helper_rest(path),
        Some(
            "stream.mjpeg"
                | "stream.avcc"
                | "config"
                | "health"
                | "ax"
                | "foreground"
                | "panel/1/stream.avcc"
                | "panel/3/stream.avcc"
                | "webrtc/offer"
                | "webrtc/close"
        )
    )
}

pub(super) fn is_mutable_path(path: &str) -> bool {
    matches!(
        path,
        "/vendor/serve-emu/webrtc/offer"
            | "/vendor/serve-emu/webrtc/close"
            | "/vendor/serve-emu/api/screenshot"
            | "/vendor/serve-emu/api/stream-mode"
            | "/vendor/serve-emu/api/stream-settings"
            | "/vendor/serve-emu/api/fold"
            | "/vendor/serve-sim/api/screenshot"
    ) || matches!(
        serve_sim_helper_rest(path),
        Some("webrtc/offer" | "webrtc/close")
    )
}

pub(super) fn is_allowed_ws_path(path: &str) -> bool {
    matches!(
        path,
        "/api/devices/ws" | "/vendor/serve-sim/helper/ws" | "/vendor/serve-emu/ws"
    )
}

pub(super) fn webrtc_signal_kind(path: &str) -> Option<&'static str> {
    if path.ends_with("/webrtc/offer") {
        Some("offer")
    } else if path.ends_with("/webrtc/close") {
        Some("close")
    } else {
        None
    }
}

pub(super) fn has_unsafe_path_segment(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    path.split('/').any(|seg| seg == "." || seg == "..")
        || lower.contains("%2e")
        || lower.contains("%2f")
        || lower.contains("%5c")
        || path.contains('\\')
}

/// Fixed name of a hub route for the host log. A hub path can carry a device id, so it is never logged itself.
pub(super) fn hub_route_label(path: &str) -> &'static str {
    match path {
        "/api/devices" => "devices",
        "/api/devices/ws" => "devices_socket",
        "/vendor/serve-emu/health" => "emulator_health",
        "/vendor/serve-emu/ws" => "emulator_socket",
        "/vendor/serve-sim/helper/ws" => "simulator_socket",
        _ if webrtc_signal_kind(path).is_some() => "webrtc",
        _ if path.ends_with("/stream.mjpeg") => "simulator_mjpeg",
        _ if path.ends_with("/stream.avcc") => "simulator_avcc",
        _ if path.starts_with("/vendor/serve-emu/") => "emulator_api",
        _ if path.starts_with("/vendor/serve-sim/") => "simulator_api",
        _ => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_labels_never_carry_the_path() {
        for (path, label) in [
            ("/api/devices", "devices"),
            (
                "/vendor/serve-sim/helper/SECRET/stream.mjpeg",
                "simulator_mjpeg",
            ),
            (
                "/vendor/serve-sim/helper/SECRET/panel/1/stream.avcc",
                "simulator_avcc",
            ),
            ("/vendor/serve-sim/helper/SECRET/webrtc/offer", "webrtc"),
            ("/vendor/serve-sim/helper/SECRET/config", "simulator_api"),
            ("/vendor/serve-emu/api/screenshot", "emulator_api"),
            ("/SECRET", "other"),
        ] {
            assert_eq!(hub_route_label(path), label);
        }
    }

    #[test]
    fn android_routes_preserve_method_boundaries() {
        assert!(is_allowed_path("/vendor/serve-emu/api/devices"));
        assert!(is_allowed_path("/vendor/serve-emu/health"));
        assert!(is_mutable_path("/vendor/serve-emu/api/stream-settings"));
        assert!(is_mutable_path("/vendor/serve-emu/webrtc/offer"));
        assert!(!is_allowed_path("/vendor/serve-emu/webrtc/offer"));
        assert!(is_allowed_ws_path("/vendor/serve-emu/ws"));
        assert!(!is_allowed_path("/vendor/serve-emu/api/unknown"));
        assert!(is_allowed_path("/vendor/serve-sim/helper/u1/stream.mjpeg"));
        assert!(is_allowed_path(
            "/vendor/serve-sim/helper/u1/panel/3/stream.avcc"
        ));
        assert!(!is_allowed_path(
            "/vendor/serve-sim/helper/u1/panel/2/stream.avcc"
        ));
        assert!(!is_allowed_path("/vendor/serve-sim/helper//stream.mjpeg"));
        assert!(!is_allowed_path(
            "/vendor/serve-sim/helper/a/b/stream.mjpeg"
        ));
        assert!(is_mutable_path("/vendor/serve-sim/helper/u1/webrtc/close"));
        assert_eq!(
            webrtc_signal_kind("/vendor/serve-sim/helper/u1/webrtc/close"),
            Some("close")
        );
        assert_eq!(
            webrtc_signal_kind("/vendor/serve-emu/webrtc/offer"),
            Some("offer")
        );
        assert_eq!(webrtc_signal_kind("/vendor/serve-emu/webrtc/other"), None);
    }
}
