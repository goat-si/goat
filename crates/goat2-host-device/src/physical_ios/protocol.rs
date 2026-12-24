use super::PhysicalIosError;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceClass {
    Iphone,
    Ipad,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransportKind {
    Usb,
    Wifi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Orientation {
    Portrait,
    LandscapeRight,
    PortraitUpsideDown,
    LandscapeLeft,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextInputStrategy {
    AsciiHid,
    PasteboardCmdV,
}

impl Orientation {
    pub fn rotation_degrees(&self) -> u16 {
        match self {
            Self::Portrait => 0,
            Self::LandscapeRight => 90,
            Self::PortraitUpsideDown => 180,
            Self::LandscapeLeft => 270,
        }
    }
    /// Rotation token the sidecar's `transform_hid_point` expects (same matrix as the Rust
    /// `transform_hid_point` below).
    pub fn hid_rotation(&self) -> &'static str {
        match self {
            Self::Portrait => "rot0",
            Self::LandscapeRight => "rot90",
            Self::PortraitUpsideDown => "rot180",
            Self::LandscapeLeft => "rot270",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhysicalDeviceInfo {
    pub udid: String,
    pub name: String,
    pub product_type: String,
    pub device_class: DeviceClass,
    pub ios_version: String,
    pub transport: TransportKind,
    pub paired_wifi: bool,
    /// Authoritative CoreDevice lock state when the sidecar could read it; `None` when unknown
    /// (never inferred from `PasswordProtected`, which only says a passcode exists).
    #[serde(default)]
    pub locked: Option<bool>,
    /// Developer Mode status reported by the sidecar or observed on readiness/observe probes
    /// (`Some(false)` when Developer Mode is off on iOS 16+; `None` when unknown).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub developer_mode: Option<bool>,
    pub paused: bool,
    pub allow_control: bool,
    pub orientation: Orientation,
    pub scale_factor: f64,
    pub scale_factor_estimated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wifi_host: Option<String>,
}
impl PhysicalDeviceInfo {
    pub fn classify_product_type(product_type: &str) -> DeviceClass {
        if product_type.starts_with("iPad") {
            DeviceClass::Ipad
        } else {
            DeviceClass::Iphone
        }
    }
    pub fn default_scale_for(class: DeviceClass) -> f64 {
        match class {
            DeviceClass::Ipad => 2.0,
            DeviceClass::Iphone => 3.0,
        }
    }
    pub fn resolve_scale(reported: Option<f64>, class: DeviceClass) -> (f64, bool) {
        match reported {
            Some(s) if s.is_finite() && s > 0.0 => (s, false),
            _ => (Self::default_scale_for(class), true),
        }
    }
}
/// The major version in an iOS or iPadOS version string, with or without the OS name discovery
/// may put in front ("18.6.2", "iOS 18.6.2", "iPadOS 18.6.2"). For diagnostics only: whether live
/// video works is the daemon's per-device capability, never the version.
pub fn parse_ios_major_version(version: &str) -> Option<u32> {
    let version = version.trim();
    let number = match version.split_once(char::is_whitespace) {
        Some((os, rest)) if os.eq_ignore_ascii_case("ios") || os.eq_ignore_ascii_case("ipados") => {
            rest.trim_start()
        }
        Some(_) => return None,
        None => version,
    };
    let mut parts = number.split('.');
    let major = parts.next()?;
    if major.is_empty()
        || !major.bytes().all(|b| b.is_ascii_digit())
        || parts.any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    major.parse().ok()
}

/// Prefer Pasteboard + Cmd+V by default even for ASCII so Korean 2-beolsik and other
/// non-Latin iOS IMEs never garble ASCII text; callers can still request `AsciiHid` explicitly.
pub fn select_text_input_strategy(_text: &str) -> TextInputStrategy {
    TextInputStrategy::PasteboardCmdV
}

/// Reject encoded and path-like device identifiers before using them at any boundary.
pub fn validate_udid(raw: &str) -> Result<String, PhysicalIosError> {
    if raw.is_empty() || raw.len() > 64 || !raw.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
    {
        return Err(PhysicalIosError::InvalidInput("invalid input".into()));
    }
    Ok(raw.to_ascii_uppercase())
}

/// Validate a reverse-DNS bundle identifier, preserving original casing and allowing `_`
/// characters used by real iOS/macOS bundle IDs (`PD-106`, e.g. `com.example.My_App`).
pub fn validate_bundle_id(raw: &str) -> Result<String, PhysicalIosError> {
    if raw.is_empty()
        || raw.split('.').any(|part| {
            part.is_empty()
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
    {
        return Err(PhysicalIosError::InvalidInput("invalid input".into()));
    }
    Ok(raw.to_owned())
}

pub const DEFAULT_BLOCKED_BUNDLE_PREFIXES: &[&str] = &[
    "com.apple.passbook",
    "com.apple.wallet",
    "com.apple.passwords",
    "com.chase",
    "com.citi",
    "com.capitalone",
    "com.squareup.cash",
    "com.robinhood",
    "com.revolut",
    "com.wise",
    "com.kakaopay",
    "com.kakaobank",
    "com.vivarepublica.cash",
    "com.viva.republica.toss",
    "viva.republica.toss",
    "com.shinhan",
    "com.kbstar",
    "com.kbcard",
    "com.nhbank",
    "com.wooribank",
    "com.hanabank",
    "com.okta",
    "com.duosecurity",
    "com.1password",
    "com.bitwarden",
    "io.metamask",
    "com.ledger",
    "com.bankofamerica",
    "com.wellsfargo",
    "com.paypal",
    "com.venmo",
    "com.coinbase",
    "com.binance",
    "com.google.authenticator",
    "com.microsoft.azureauthenticator",
    "com.agilebits.onepassword",
];

/// Invalid bundle IDs and invalid configured entries fail closed.
pub fn is_bundle_blocked(bundle_id: &str, extra_blocked: &[String]) -> bool {
    let Ok(bundle) = validate_bundle_id(bundle_id) else {
        return true;
    };
    let bundle_lower = bundle.to_ascii_lowercase();
    DEFAULT_BLOCKED_BUNDLE_PREFIXES
        .iter()
        .copied()
        .chain(extra_blocked.iter().map(String::as_str))
        .any(|prefix| match validate_bundle_id(prefix) {
            Ok(prefix) => {
                let prefix_lower = prefix.to_ascii_lowercase();
                bundle_lower == prefix_lower
                    || bundle_lower
                        .strip_prefix(&prefix_lower)
                        .is_some_and(|suffix| suffix.starts_with('.'))
            }
            Err(_) => true,
        })
}

pub const LAN_WIFI_HOST_DIAGNOSTIC: &str = "iOS kernel requires same-LAN/router or USB for CoreDevice RemotePairing; connect from a LAN-local GOAT 2 host and access remotely via Pen 2 mesh";

/// Validate an explicit LAN IP (`wifi_host`) for CoreDevice RemotePairing.
///
/// A private address is eligible for a connection attempt. It cannot establish
/// device trust or prove that a VPN permits access to the local network.
pub fn validate_lan_wifi_host(host: &str) -> Result<String, PhysicalIosError> {
    if host.is_empty() || host.contains('%') {
        return Err(PhysicalIosError::RemoteVpnBlocked);
    }
    let ip: std::net::IpAddr = host
        .parse()
        .map_err(|_| PhysicalIosError::RemoteVpnBlocked)?;
    let is_lan = match ip {
        // Shared address space (100.64.0.0/10) is outside both ranges.
        std::net::IpAddr::V4(v4) => v4.is_private() || v4.is_link_local(),
        std::net::IpAddr::V6(v6) => {
            let seg0 = v6.segments()[0];
            // The IPv6 block of a tailnet lies inside the unique-local range.
            let tailnet = v6.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0];
            // fe80::/10 link-local or fc00::/7 unique-local (ULA)
            !tailnet && ((seg0 & 0xffc0) == 0xfe80 || (seg0 & 0xfe00) == 0xfc00)
        }
    };
    if is_lan {
        Ok(host.to_owned())
    } else {
        Err(PhysicalIosError::RemoteVpnBlocked)
    }
}

/// Rotate normalized HID coordinates. rot270 was verified on hardware;
/// rot90 and rot180 still require hardware matrix verification.
pub fn transform_hid_point(
    sx: f64,
    sy: f64,
    orientation: Orientation,
) -> Result<(f64, f64), PhysicalIosError> {
    if !sx.is_finite()
        || !sy.is_finite()
        || !(0.0..=1.0).contains(&sx)
        || !(0.0..=1.0).contains(&sy)
    {
        return Err(PhysicalIosError::InvalidInput("invalid input".into()));
    }
    Ok(match orientation {
        Orientation::Portrait => (sx, sy),
        Orientation::LandscapeRight => (sy, 1.0 - sx),
        Orientation::PortraitUpsideDown => (1.0 - sx, 1.0 - sy),
        Orientation::LandscapeLeft => (1.0 - sy, sx),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_and_route_failures_have_distinct_recovery_steps() {
        for (failure, code, hint) in [
            (
                PhysicalIosError::PairingRequired,
                "pairing_required",
                "trust",
            ),
            (PhysicalIosError::WifiUnavailable, "wifi_unavailable", "VPN"),
            (
                PhysicalIosError::RemoteVpnBlocked,
                "remote_vpn_blocked",
                "LAN",
            ),
        ] {
            assert_eq!(failure.code(), code);
            assert!(failure.public_message().contains(hint));
            assert!(!failure.retryable());
        }
    }

    #[test]
    fn validates_identifiers_and_blocks_only_at_bundle_boundaries() {
        assert_eq!(validate_udid("a1-b2").unwrap(), "A1-B2");
        for invalid in ["", "../abc", "%2f", "abc/def", "a\nb", "a b"] {
            assert!(validate_udid(invalid).is_err(), "{invalid:?}");
        }
        assert!(is_bundle_blocked("COM.APPLE.PASSBOOK.card", &[]));
        assert!(is_bundle_blocked("com.vivarepublica.cash", &[]));
        assert!(is_bundle_blocked("com.vivarepublica.cash.widget", &[]));
        assert!(!is_bundle_blocked("com.apple.passbookish", &[]));
        assert!(is_bundle_blocked("com.apple..passbook", &[]));
        assert!(is_bundle_blocked("com.example.app", &["bad.".into()]));
    }

    #[test]
    fn validate_bundle_id_preserves_casing_and_allows_underscores_pd106() {
        assert_eq!(
            validate_bundle_id("com.example.My_App").unwrap(),
            "com.example.My_App"
        );
        assert_eq!(
            validate_bundle_id("com.apple.Image_Capture").unwrap(),
            "com.apple.Image_Capture"
        );
        assert!(!is_bundle_blocked("com.example.My_App", &[]));
        assert!(is_bundle_blocked("COM.APPLE.WALLET", &[]));
        assert!(is_bundle_blocked(
            "com.example.My_App.Child",
            &["com.example.my_app".into()]
        ));
        for invalid in ["", ".com.app", "com.app.", "com..app", "com/app", "com app"] {
            assert!(validate_bundle_id(invalid).is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn transforms_and_validates_coordinates() {
        assert_eq!(
            transform_hid_point(0.25, 0.5, Orientation::Portrait).unwrap(),
            (0.25, 0.5)
        );
        assert_eq!(
            transform_hid_point(0.25, 0.5, Orientation::LandscapeRight).unwrap(),
            (0.5, 0.75)
        );
        assert_eq!(
            transform_hid_point(0.25, 0.5, Orientation::PortraitUpsideDown).unwrap(),
            (0.75, 0.5)
        );
        assert_eq!(
            transform_hid_point(0.25, 0.5, Orientation::LandscapeLeft).unwrap(),
            (0.5, 0.25)
        );
        for value in [f64::NAN, f64::INFINITY, -0.1, 1.1] {
            assert!(transform_hid_point(value, 0.5, Orientation::Portrait).is_err());
        }
    }

    #[test]
    fn chooses_unicode_safe_text_strategy() {
        for input in ["hello", "한글", "漢字", "🙂"] {
            assert_eq!(
                select_text_input_strategy(input),
                TextInputStrategy::PasteboardCmdV,
                "{input:?}"
            );
        }
    }
}
