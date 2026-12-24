//! Which hub paths the device hub proxy forwards, and the fixed names it logs them under.

use std::sync::OnceLock;

use regex::Regex;

pub(super) fn allowed_paths() -> &'static [Regex] {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            r"^/api/devices$",
            r"^/vendor/serve-emu/api$",
            r"^/vendor/serve-emu/api/(devices|screenshot|stream-mode|stream-settings|accessibility|fold)$",
            r"^/vendor/serve-emu/health$",
            r"^/vendor/serve-sim/api$",
            r"^/vendor/serve-sim/api/screenshot$",
            r"^/vendor/serve-sim/api/event-log(/events)?$",
            r"^/vendor/serve-sim/helper/[^/]+/(stream\.mjpeg|stream\.avcc|config|health|ax|foreground)$",
            r"^/vendor/serve-sim/helper/[^/]+/panel/(1|3)/stream\.avcc$",
            r"^/vendor/serve-sim/helper/[^/]+/webrtc/(offer|close)$",
            r"^/vendor/serve-sim/appstate$",
        ]
        .into_iter()
        .map(|p| Regex::new(p).expect("valid allowed path regex"))
        .collect()
    })
}

pub(super) fn mutable_paths() -> &'static [Regex] {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            r"^/vendor/serve-emu/webrtc/(offer|close)$",
            r"^/vendor/serve-emu/api/(screenshot|stream-mode|stream-settings|fold)$",
            r"^/vendor/serve-sim/api/screenshot$",
            r"^/vendor/serve-sim/helper/[^/]+/webrtc/(offer|close)$",
        ]
        .into_iter()
        .map(|p| Regex::new(p).expect("valid mutable path regex"))
        .collect()
    })
}

pub(super) fn allowed_ws_paths() -> &'static [Regex] {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            r"^/api/devices/ws$",
            r"^/vendor/serve-sim/helper/ws$",
            r"^/vendor/serve-emu/ws$",
        ]
        .into_iter()
        .map(|p| Regex::new(p).expect("valid ws path regex"))
        .collect()
    })
}

pub(super) fn webrtc_signal_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"/webrtc/(offer|close)$").expect("valid webrtc regex"))
}

pub(super) fn has_unsafe_path_segment(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    path.split('/').any(|seg| seg == "." || seg == "..")
        || lower.contains("%2e")
        || lower.contains("%2f")
        || lower.contains("%5c")
        || path.contains('\\')
}

pub(super) fn matches_any(patterns: &[Regex], path: &str) -> bool {
    patterns.iter().any(|re| re.is_match(path))
}

/// Fixed name of a hub route for the host log. A hub path can carry a device id, so it is never logged itself.
pub(super) fn hub_route_label(path: &str) -> &'static str {
    match path {
        "/api/devices" => "devices",
        "/api/devices/ws" => "devices_socket",
        "/vendor/serve-emu/health" => "emulator_health",
        "/vendor/serve-emu/ws" => "emulator_socket",
        "/vendor/serve-sim/helper/ws" => "simulator_socket",
        _ if webrtc_signal_re().is_match(path) => "webrtc",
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
        assert!(matches_any(
            allowed_paths(),
            "/vendor/serve-emu/api/devices"
        ));
        assert!(matches_any(allowed_paths(), "/vendor/serve-emu/health"));
        assert!(matches_any(
            mutable_paths(),
            "/vendor/serve-emu/api/stream-settings"
        ));
        assert!(matches_any(
            mutable_paths(),
            "/vendor/serve-emu/webrtc/offer"
        ));
        assert!(!matches_any(
            allowed_paths(),
            "/vendor/serve-emu/webrtc/offer"
        ));
        assert!(matches_any(allowed_ws_paths(), "/vendor/serve-emu/ws"));
        assert!(!matches_any(
            allowed_paths(),
            "/vendor/serve-emu/api/unknown"
        ));
    }
}
