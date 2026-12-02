//! Zero-prompt desktop applications and visible windows listing for the composer `@` picker
//! (PRD `G37` + `D-2026-12-01-Q`).
//!
//! Served by the reserved-read `list_desktop_apps` host command (`host_status.desktopApps`
//! advertises availability). Calling `list_desktop_apps` MUST NEVER trigger a macOS Accessibility
//! or Screen Recording TCC prompt: visible window titles are included only when already permitted
//! (checked via `CGPreflightScreenCaptureAccess`).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Maximum number of desktop apps returned in a single [DesktopAppsListing].
pub const MAX_DESKTOP_APPS: usize = 500;
/// Maximum number of visible windows attached to one [DesktopAppEntry].
pub const MAX_DESKTOP_APP_WINDOWS: usize = 32;
/// Maximum number of search aliases (localized name, English name, bundle id, FS name) per app.
pub const MAX_DESKTOP_APP_ALIASES: usize = 16;
/// Maximum UTF-16 code units for an app id, app name, alias, or window title.
pub const MAX_DESKTOP_APP_LABEL_UTF16: usize = 256;
/// Maximum UTF-16 code units for a bundle path.
pub const MAX_DESKTOP_APP_PATH_UTF16: usize = 2048;
/// Maximum UTF-16 code units for a native app icon bundle/app identifier.
pub const MAX_NATIVE_APP_ICON_ID_UTF16: usize = 512;
/// Maximum UTF-16 code units for a native app icon display name lookup.
pub const MAX_NATIVE_APP_ICON_DISPLAY_NAME_UTF16: usize = 160;
/// Maximum UTF-16 code units for a desktop app's relative or inline PNG icon URL.
pub const MAX_DESKTOP_APP_ICON_URL_UTF16: usize = 4096;

fn plain_line(s: &str) -> bool {
    !s.chars()
        .any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}')
}

fn valid_label(s: &str) -> bool {
    (1..=MAX_DESKTOP_APP_LABEL_UTF16).contains(&s.encode_utf16().count())
        && s.trim() == s
        && plain_line(s)
}

fn valid_path(s: &str) -> bool {
    (1..=MAX_DESKTOP_APP_PATH_UTF16).contains(&s.encode_utf16().count())
        && s.trim() == s
        && plain_line(s)
}

fn valid_app_identifier(s: &str) -> bool {
    (1..=MAX_NATIVE_APP_ICON_ID_UTF16).contains(&s.encode_utf16().count())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn valid_display_name(s: &str) -> bool {
    (1..=MAX_NATIVE_APP_ICON_DISPLAY_NAME_UTF16).contains(&s.encode_utf16().count())
        && s.trim() == s
        && plain_line(s)
        && !s.contains('/')
        && !s.contains('\\')
}

fn valid_icon_url(s: &str) -> bool {
    if !(1..=MAX_DESKTOP_APP_ICON_URL_UTF16).contains(&s.encode_utf16().count())
        || !plain_line(s)
        || s.chars().any(char::is_whitespace)
    {
        return false;
    }
    if let Some(rest) = s.strip_prefix("/api/assets/") {
        let Some((token, name)) = rest.split_once('/') else {
            return false;
        };
        if token.is_empty()
            || name.is_empty()
            || name.contains('/')
            || name.contains('\\')
            || name.contains('?')
            || name.contains('#')
            || token == "."
            || token == ".."
            || name == "."
            || name == ".."
        {
            return false;
        }
        return token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    }
    if let Some(b64) = s.strip_prefix("data:image/png;base64,") {
        return !b64.is_empty()
            && b64
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='));
    }
    false
}

/// Reference to a native desktop application whose icon the host should resolve and serve as PNG
/// (matches GOAT 1 `NativeAppIconReference` plus `bundle-id` alias).
#[derive(Debug, Clone, PartialEq, Eq, Hash, TS, JsonSchema)]
#[serde(tag = "_tag", deny_unknown_fields)]
pub enum NativeAppIconRef {
    /// macOS `.app` bundle path (strictly validated on the host against traversal/symlinks).
    #[serde(rename = "app-path", rename_all = "camelCase")]
    #[schemars(extend("additionalProperties" = false))]
    AppPath {
        #[schemars(length(min = 1, max = 2048))]
        path: String,
    },
    /// macOS bundle identifier (e.g. `"com.apple.Safari"`).
    #[serde(rename = "bundle-id", rename_all = "camelCase")]
    #[schemars(extend("additionalProperties" = false))]
    BundleId {
        #[schemars(length(min = 1, max = 512), regex(pattern = r"^[A-Za-z0-9._-]+$"))]
        bundle_id: String,
    },
    /// GOAT 1 `app-id` identifier (macOS bundle identifier or app id, e.g. `"com.apple.Safari"`).
    #[serde(rename = "app-id", rename_all = "camelCase")]
    #[schemars(extend("additionalProperties" = false))]
    AppId {
        #[schemars(length(min = 1, max = 512), regex(pattern = r"^[A-Za-z0-9._-]+$"))]
        app_id: String,
    },
    /// App display name fallback (e.g. `"Safari"`).
    #[serde(rename = "display-name", rename_all = "camelCase")]
    #[schemars(extend("additionalProperties" = false))]
    DisplayName {
        #[schemars(
            length(min = 1, max = 160),
            regex(
                pattern = r"^[^\s/\\\x00-\x1f\x7f-\x9f\u2028\u2029]([^/\\\x00-\x1f\x7f-\x9f\u2028\u2029]*[^\s/\\\x00-\x1f\x7f-\x9f\u2028\u2029])?$"
            )
        )]
        display_name: String,
    },
}

impl NativeAppIconRef {
    pub fn valid(&self) -> bool {
        match self {
            Self::AppPath { path } => valid_path(path),
            Self::BundleId { bundle_id } => valid_app_identifier(bundle_id),
            Self::AppId { app_id } => valid_app_identifier(app_id),
            Self::DisplayName { display_name } => valid_display_name(display_name),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "_tag", deny_unknown_fields)]
enum NativeAppIconRefWire {
    #[serde(rename = "app-path", rename_all = "camelCase")]
    AppPath { path: String },
    #[serde(rename = "bundle-id", rename_all = "camelCase")]
    BundleId { bundle_id: String },
    #[serde(rename = "app-id", rename_all = "camelCase")]
    AppId { app_id: String },
    #[serde(rename = "display-name", rename_all = "camelCase")]
    DisplayName { display_name: String },
}

impl Serialize for NativeAppIconRef {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if !self.valid() {
            return Err(serde::ser::Error::custom(
                "invalid native app icon reference",
            ));
        }
        match self {
            Self::AppPath { path } => NativeAppIconRefWire::AppPath { path: path.clone() },
            Self::BundleId { bundle_id } => NativeAppIconRefWire::BundleId {
                bundle_id: bundle_id.clone(),
            },
            Self::AppId { app_id } => NativeAppIconRefWire::AppId {
                app_id: app_id.clone(),
            },
            Self::DisplayName { display_name } => NativeAppIconRefWire::DisplayName {
                display_name: display_name.clone(),
            },
        }
        .serialize(s)
    }
}

impl<'de> Deserialize<'de> for NativeAppIconRef {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let bad = || serde::de::Error::custom("invalid native app icon reference");
        let w = NativeAppIconRefWire::deserialize(d).map_err(|_| bad())?;
        let v = match w {
            NativeAppIconRefWire::AppPath { path } => Self::AppPath { path },
            NativeAppIconRefWire::BundleId { bundle_id } => Self::BundleId { bundle_id },
            NativeAppIconRefWire::AppId { app_id } => Self::AppId { app_id },
            NativeAppIconRefWire::DisplayName { display_name } => {
                Self::DisplayName { display_name }
            }
        };
        if v.valid() { Ok(v) } else { Err(bad()) }
    }
}

/// Typed reason why Computer Use is currently unavailable or degraded on this host so the `@`
/// picker can render a calm inline notice without failing or triggering OS permission prompts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DesktopAppsUnavailableReason {
    ComputerUseDisabled,
    UnsupportedPlatform,
    PermissionsNeeded,
    HelperUnavailable,
}

/// One visible window of a running desktop application, included only when already permitted
/// without triggering an OS permission prompt.
#[derive(Debug, Clone, PartialEq, Eq, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DesktopAppWindow {
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub window_id: u64,
    #[schemars(
        length(min = 1, max = 256),
        regex(
            pattern = r"^[^\s\x00-\x1f\x7f-\x9f\u2028\u2029]([^\x00-\x1f\x7f-\x9f\u2028\u2029]*[^\s\x00-\x1f\x7f-\x9f\u2028\u2029])?$"
        )
    )]
    pub title: String,
}

impl DesktopAppWindow {
    fn valid(&self) -> bool {
        self.window_id <= crate::limits::MAX_SAFE_WIRE_INTEGER && valid_label(&self.title)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DesktopAppWindowWire {
    #[serde(with = "crate::serde_util::safe_u64")]
    window_id: u64,
    title: String,
}

impl Serialize for DesktopAppWindow {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if !self.valid() {
            return Err(serde::ser::Error::custom("invalid desktop app window"));
        }
        DesktopAppWindowWire {
            window_id: self.window_id,
            title: self.title.clone(),
        }
        .serialize(s)
    }
}

impl<'de> Deserialize<'de> for DesktopAppWindow {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let bad = || serde::de::Error::custom("invalid desktop app window");
        let w = DesktopAppWindowWire::deserialize(d).map_err(|_| bad())?;
        let v = Self {
            window_id: w.window_id,
            title: w.title,
        };
        if v.valid() { Ok(v) } else { Err(bad()) }
    }
}

/// One running or installed desktop application returned by `list_desktop_apps` for the `@` picker.
#[derive(Debug, Clone, PartialEq, Eq, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schemars(extend("required" = ["id", "name", "running", "frontmost", "installed", "alwaysAllowed"]))]
pub struct DesktopAppEntry {
    /// Canonical app identifier used for computer use targeting and approvals (macOS bundle id
    /// such as `"com.apple.Safari"`, or display name / executable fallback).
    #[schemars(
        length(min = 1, max = 256),
        regex(
            pattern = r"^[^\s\x00-\x1f\x7f-\x9f\u2028\u2029]([^\x00-\x1f\x7f-\x9f\u2028\u2029]*[^\s\x00-\x1f\x7f-\x9f\u2028\u2029])?$"
        )
    )]
    pub id: String,
    /// Human-readable display name (localized when available, e.g. `"Notes"` or `"메모"`).
    #[schemars(
        length(min = 1, max = 256),
        regex(
            pattern = r"^[^\s\x00-\x1f\x7f-\x9f\u2028\u2029]([^\x00-\x1f\x7f-\x9f\u2028\u2029]*[^\s\x00-\x1f\x7f-\x9f\u2028\u2029])?$"
        )
    )]
    pub name: String,
    /// macOS bundle identifier when known (e.g. `"com.apple.Notes"`).
    #[ts(optional)]
    #[schemars(with = "String", length(min = 1, max = 256))]
    pub bundle_id: Option<String>,
    /// Filesystem path to the `.app` bundle or executable when known.
    #[ts(optional)]
    #[schemars(with = "String", length(min = 1, max = 2048))]
    pub path: Option<String>,
    /// Optional host-served relative asset URL (`/api/assets/<token>/native-app-icon.png`) or
    /// inline PNG data URL for this app's icon when already cached or resolved without blocking.
    #[ts(optional)]
    #[schemars(
        with = "String",
        length(min = 1, max = 4096),
        regex(
            pattern = r"^(/api/assets/[A-Za-z0-9._-]+/[^/\\?#\s\x00-\x1f\x7f-\x9f\u2028\u2029]+|data:image/png;base64,[A-Za-z0-9+/=]+)$"
        )
    )]
    pub icon_url: Option<String>,
    /// Search aliases combining localized name, English/filesystem name, and bundle identifier
    /// (e.g. `["메모", "Notes", "com.apple.Notes"]`) so queries in any locale find the app.
    #[ts(optional, as = "Option<Vec<String>>")]
    #[schemars(length(max = 16))]
    pub aliases: Vec<String>,
    /// True when the app currently has a running GUI process.
    pub running: bool,
    /// True when this app is the currently frontmost/active desktop application.
    pub frontmost: bool,
    /// True when the app was discovered via Spotlight or installed applications folders
    /// (`/Applications`, `~/Applications`, `/System/Applications`).
    pub installed: bool,
    /// True when this app is Always Allowed in the queried `threadId` (`cua::approvals`).
    /// Always `false` when `threadId` is omitted.
    pub always_allowed: bool,
    /// Running process PID when `running` is true and known.
    #[ts(optional)]
    #[schemars(with = "u32")]
    pub pid: Option<u32>,
    /// Last-used RFC 3339 timestamp from macOS Spotlight (`kMDItemLastUsedDate_Ranking`) when
    /// available for day-1 recency ranking.
    #[ts(optional)]
    #[schemars(with = "String", regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub last_used_at: Option<String>,
    /// OS-level launch/use count from macOS Spotlight (`kMDItemUseCount`) when available.
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "u64")]
    pub use_count: Option<u64>,
    /// Visible windows for this running app. Omitted when empty or when window titles cannot be
    /// read without prompting for OS permissions.
    #[ts(optional, as = "Option<Vec<DesktopAppWindow>>")]
    #[schemars(length(max = 32))]
    pub windows: Vec<DesktopAppWindow>,
}

impl DesktopAppEntry {
    fn valid(&self) -> bool {
        valid_label(&self.id)
            && valid_label(&self.name)
            && self.bundle_id.as_deref().is_none_or(valid_label)
            && self.path.as_deref().is_none_or(valid_path)
            && self.icon_url.as_deref().is_none_or(valid_icon_url)
            && self.aliases.len() <= MAX_DESKTOP_APP_ALIASES
            && self.aliases.iter().all(|a| valid_label(a))
            && self
                .last_used_at
                .as_deref()
                .is_none_or(crate::serde_util::is_rfc3339)
            && self
                .use_count
                .is_none_or(|c| c <= crate::limits::MAX_SAFE_WIRE_INTEGER)
            && self.windows.len() <= MAX_DESKTOP_APP_WINDOWS
            && self.windows.iter().all(DesktopAppWindow::valid)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DesktopAppEntryWire {
    id: String,
    name: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    bundle_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    path: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    icon_url: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    aliases: Vec<String>,
    running: bool,
    #[serde(default)]
    frontmost: bool,
    installed: bool,
    always_allowed: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    pid: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    last_used_at: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    use_count: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    windows: Vec<DesktopAppWindow>,
}

impl Serialize for DesktopAppEntry {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if !self.valid() {
            return Err(serde::ser::Error::custom("invalid desktop app entry"));
        }
        DesktopAppEntryWire {
            id: self.id.clone(),
            name: self.name.clone(),
            bundle_id: self.bundle_id.clone(),
            path: self.path.clone(),
            icon_url: self.icon_url.clone(),
            aliases: self.aliases.clone(),
            running: self.running,
            frontmost: self.frontmost,
            installed: self.installed,
            always_allowed: self.always_allowed,
            pid: self.pid,
            last_used_at: self.last_used_at.clone(),
            use_count: self.use_count,
            windows: self.windows.clone(),
        }
        .serialize(s)
    }
}

impl<'de> Deserialize<'de> for DesktopAppEntry {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let bad = || serde::de::Error::custom("invalid desktop app entry");
        let w = DesktopAppEntryWire::deserialize(d).map_err(|_| bad())?;
        let v = Self {
            id: w.id,
            name: w.name,
            bundle_id: w.bundle_id,
            path: w.path,
            icon_url: w.icon_url,
            aliases: w.aliases,
            running: w.running,
            frontmost: w.frontmost,
            installed: w.installed,
            always_allowed: w.always_allowed,
            pid: w.pid,
            last_used_at: w.last_used_at,
            use_count: w.use_count,
            windows: w.windows,
        };
        if v.valid() { Ok(v) } else { Err(bad()) }
    }
}

/// Answer to `list_desktop_apps`: currently running GUI apps (with visible window titles when
/// already permitted without prompting) and installed desktop apps, annotated with Spotlight
/// usage ranking signals, localized aliases, per-thread `alwaysAllowed` status, whether Computer
/// Use is enabled on this host, and a typed `unavailableReason` when degraded or unavailable.
#[derive(Debug, Clone, PartialEq, Eq, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schemars(extend("required" = ["platform", "computerUseEnabled", "windowTitlesAvailable", "apps"]))]
pub struct DesktopAppsListing {
    pub platform: crate::ComputerUsePlatform,
    pub computer_use_enabled: bool,
    pub window_titles_available: bool,
    #[ts(optional)]
    #[schemars(with = "DesktopAppsUnavailableReason")]
    pub unavailable_reason: Option<DesktopAppsUnavailableReason>,
    #[ts(optional)]
    #[schemars(with = "crate::ThreadId")]
    pub thread_id: Option<crate::ThreadId>,
    #[schemars(length(max = 500))]
    pub apps: Vec<DesktopAppEntry>,
}

impl DesktopAppsListing {
    fn valid(&self) -> bool {
        self.apps.len() <= MAX_DESKTOP_APPS && self.apps.iter().all(DesktopAppEntry::valid)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DesktopAppsListingWire {
    platform: crate::ComputerUsePlatform,
    computer_use_enabled: bool,
    window_titles_available: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    unavailable_reason: Option<DesktopAppsUnavailableReason>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    thread_id: Option<crate::ThreadId>,
    apps: Vec<DesktopAppEntry>,
}

impl Serialize for DesktopAppsListing {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if !self.valid() {
            return Err(serde::ser::Error::custom("invalid desktop apps listing"));
        }
        DesktopAppsListingWire {
            platform: self.platform.clone(),
            computer_use_enabled: self.computer_use_enabled,
            window_titles_available: self.window_titles_available,
            unavailable_reason: self.unavailable_reason,
            thread_id: self.thread_id.clone(),
            apps: self.apps.clone(),
        }
        .serialize(s)
    }
}

impl<'de> Deserialize<'de> for DesktopAppsListing {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let bad = || serde::de::Error::custom("invalid desktop apps listing");
        let w = DesktopAppsListingWire::deserialize(d).map_err(|_| bad())?;
        let v = Self {
            platform: w.platform,
            computer_use_enabled: w.computer_use_enabled,
            window_titles_available: w.window_titles_available,
            unavailable_reason: w.unavailable_reason,
            thread_id: w.thread_id,
            apps: w.apps,
        };
        if v.valid() { Ok(v) } else { Err(bad()) }
    }
}
