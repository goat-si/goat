//! Computer-use permissions status for Settings > Permissions (C5-38; P3-U serves it, G6 shows
//! it). Read on demand with `computer_use_permissions`; `host_status.computerUsePermissions` says
//! whether this host can answer. Pane URLs follow v1 apps/desktop/src/permissions/MacPermission.ts:1-9
//! @ 916b5ccc1b2.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

crate::open_enum! {
    /// The host's platform.
    pub enum ComputerUsePlatform => ComputerUsePlatformKnown {
    Macos => "macos",
    Windows => "windows",
    Linux => "linux",
    }
}

crate::open_enum! {
    /// Whether computer use can run now: `ready`, a grant is missing, the helper's signing
    /// identity could not be verified, the configured helper did not answer, or the driver
    /// is not available.
    pub enum ComputerUseReadiness => ComputerUseReadinessKnown {
    Ready => "ready",
    PermissionMissing => "permission_missing",
    IdentityUnverified => "identity_unverified",
    HelperUnreachable => "helper_unreachable",
    DriverUnavailable => "driver_unavailable",
    }
}

crate::open_enum! {
    /// One grant. `unknown` means the driver could not be asked or the platform has no such grant;
    /// a client never shows it as granted.
    pub enum ComputerUseGrant => ComputerUseGrantKnown {
    Granted => "granted",
    Missing => "missing",
    Undetermined => "unknown",
    }
}

crate::open_enum! {
    /// Where the active macOS computer use helper `.app` came from:
    /// - `shared_goat1_nightly`: read-only adoption of GOAT 1 Nightly's signed helper
    /// - `shared_goat1`: read-only adoption of GOAT 1 Stable's signed helper
    /// - `installed`: GOAT 2's managed copy at its fixed user-data path
    /// - `bundled`: bundled helper inside GOAT 2's app bundle
    pub enum ComputerUseHelperSource => ComputerUseHelperSourceKnown {
    SharedGoat1Nightly => "shared_goat1_nightly",
    SharedGoat1 => "shared_goat1",
    Installed => "installed",
    Bundled => "bundled",
    }
}

crate::open_enum! {
    /// Whether this host has a computer use driver: `installed` (a driver or helper resolved),
    /// `not_installed` (none yet, and this host can install the pinned, SHA-256 verified driver
    /// itself with `computer_use_install_driver`), or `missing` (none, and installing one here
    /// cannot help: an incomplete package, a macOS host outside the GOAT 2 app, an unsupported
    /// platform).
    pub enum ComputerUseDriverState => ComputerUseDriverStateKnown {
    Installed => "installed",
    NotInstalled => "not_installed",
    Missing => "missing",
    }
}

crate::open_enum! {
    /// One readiness check's result, as Settings shows it: `ready`, `action_needed` (a step by
    /// the person fixes it), `waiting` (the desktop asks on first use), `limited` (works with
    /// less, such as foreground-only input) or `unavailable`.
    pub enum ComputerUseProbeStatus => ComputerUseProbeStatusKnown {
    Ready => "ready",
    ActionNeeded => "action_needed",
    Waiting => "waiting",
    Limited => "limited",
    Unavailable => "unavailable",
    }
}

crate::open_enum! {
    /// The Linux display server the host's desktop session runs (`headless`: none).
    pub enum ComputerUseDisplayServer => ComputerUseDisplayServerKnown {
    X11 => "x11",
    Xwayland => "xwayland",
    Wayland => "wayland",
    Headless => "headless",
    }
}

/// The Linux desktop session checks, probed from the host's own session (display variables,
/// D-Bus, `XDG_RUNTIME_DIR`, the AT-SPI bus, the compositor and `/dev/uinput`) whether or not a
/// driver is installed yet. `uinputWritable` is absent where it was not probed (pure Wayland).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ComputerUseLinuxSession {
    pub display_server: ComputerUseDisplayServer,
    pub session: ComputerUseProbeStatus,
    pub atspi: ComputerUseProbeStatus,
    pub capture: ComputerUseProbeStatus,
    pub input: ComputerUseProbeStatus,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub uinput_writable: Option<bool>,
}

crate::open_enum! {
    /// Where `computer_use_install_driver` found or put the verified driver: `bundled` beside
    /// goat2-host, `bundled_materialized` (copied out of an AppImage mount), `verified_cache`
    /// (already installed and verified again) or `installed` (downloaded and installed now).
    pub enum ComputerUseDriverSource => ComputerUseDriverSourceKnown {
    Bundled => "bundled",
    BundledMaterialized => "bundled_materialized",
    VerifiedCache => "verified_cache",
    Installed => "installed",
    }
}

/// The answer to `computer_use_install_driver`: the pinned driver version now in place and where
/// it came from. Installing never turns computer use on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ComputerUseDriverInstall {
    #[schemars(length(min = 1, max = 128), regex(pattern = r"^\S+$"))]
    pub driver_version: String,
    pub source: ComputerUseDriverSource,
}

/// A system settings pane a person opens to grant a permission: its URL (1..=2048 characters, no
/// whitespace, e.g. `x-apple.systempreferences:...?Privacy_Accessibility`) and display name
/// (1..=128 characters, trimmed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ComputerUsePane {
    #[schemars(length(min = 1, max = 2048), regex(pattern = r"^\S+$"))]
    pub url: String,
    #[schemars(length(min = 1, max = 128), regex(pattern = r"^\S(.*\S)?$"))]
    pub name: String,
}

/// The two panes computer use needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ComputerUsePanes {
    pub accessibility: ComputerUsePane,
    pub screen_recording: ComputerUsePane,
}

/// The app whose macOS grants are reported in Settings > Permissions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ComputerUseGrantee {
    #[schemars(
        length(min = 1, max = 256),
        regex(
            pattern = r"^[A-Za-z0-9]+(?:[A-Za-z0-9-]*[A-Za-z0-9])?(?:\.[A-Za-z0-9]+(?:[A-Za-z0-9-]*[A-Za-z0-9])?)+$"
        )
    )]
    pub bundle_id: String,
    #[schemars(
        length(min = 1, max = 128),
        regex(pattern = r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]+$")
    )]
    pub name: String,
}

/// The answer to `computer_use_permissions`. `nextStep` is one sentence telling the person what to
/// do next (1..=1024 characters, as v1 screenCode.ts `nextStep`), or `null` when nothing is needed.
/// `checkedAt` is when the host asked the driver, in Unix milliseconds. Checked on read and on
/// write with one fixed error that never echoes input.
#[derive(Debug, Clone, PartialEq, Eq, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(extend("required" = ["platform", "state", "accessibility", "screenRecording", "nextStep", "panes", "checkedAt"]))]
pub struct ComputerUsePermissions {
    pub platform: ComputerUsePlatform,
    pub state: ComputerUseReadiness,
    pub accessibility: ComputerUseGrant,
    pub screen_recording: ComputerUseGrant,
    #[schemars(length(min = 1, max = 1024))]
    pub next_step: Option<String>,
    pub panes: ComputerUsePanes,
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub checked_at: u64,
    /// Absent until the host can name the app whose grants are reported; null is invalid.
    #[ts(optional)]
    #[schemars(with = "ComputerUseGrantee")]
    pub grantee: Option<ComputerUseGrantee>,
    /// Persisted computer use toggle (`HostSettings.computerUseEnabled`, default true). Absent on
    /// older hosts; null is invalid.
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub enabled: Option<bool>,
    /// Where the active computer use helper `.app` came from (`shared_goat1_nightly`,
    /// `shared_goat1`, `installed`, `bundled`). Absent when running without a helper or on older
    /// hosts; null is invalid.
    #[ts(optional)]
    #[schemars(with = "ComputerUseHelperSource")]
    pub helper_source: Option<ComputerUseHelperSource>,
    /// Absolute path to the active computer use helper `.app`. Absent when running without a
    /// helper or on older hosts; null is invalid.
    #[ts(optional)]
    #[schemars(
        with = "String",
        length(min = 1, max = 4096),
        regex(pattern = r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]+$")
    )]
    pub helper_path: Option<String>,
    /// Path to reveal in Finder for drag-and-drop into System Settings (the helper `.app` when
    /// active, else the enclosing GOAT app). Absent when unavailable; null is invalid.
    #[ts(optional)]
    #[schemars(
        with = "String",
        length(min = 1, max = 4096),
        regex(pattern = r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]+$")
    )]
    pub show_in_finder_path: Option<String>,
    /// True when applying newly granted permissions requires quitting and reopening GOAT (direct
    /// app mode without a separate helper). False when the separate helper handles grant refresh
    /// without restarting GOAT. Absent on older hosts; null is invalid.
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub needs_restart: Option<bool>,
    /// Optional diagnostic note explaining helper adoption fallback, installer rollback, or
    /// failure details (1..=1024 characters, plain line). Absent when none; null is invalid.
    #[ts(optional)]
    #[schemars(
        with = "String",
        length(min = 1, max = 1024),
        regex(pattern = r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]+$")
    )]
    pub diagnostic_reason: Option<String>,
    /// Whether a driver is installed, and whether this host can install the pinned one itself
    /// (`computer_use_install_driver`). Absent on older hosts; null is invalid.
    #[ts(optional)]
    #[schemars(with = "ComputerUseDriverState")]
    pub driver_state: Option<ComputerUseDriverState>,
    /// Linux only: the desktop session checks, probed with or without a driver. Absent elsewhere
    /// and on older hosts; null is invalid.
    #[ts(optional)]
    #[schemars(with = "ComputerUseLinuxSession")]
    pub linux_session: Option<ComputerUseLinuxSession>,
}

fn present_nullable<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(d)
}

/// A pane name holds no line break or other control character (the schema's `.` excludes line
/// terminators). Rust's `trim` and the schema's `\S` classify a few Unicode spaces differently;
/// that residual is in PROVENANCE.
fn plain_line(s: &str) -> bool {
    !s.chars()
        .any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}')
}

fn chars(s: &str) -> usize {
    s.chars().count()
}

impl ComputerUsePermissions {
    fn valid(&self) -> bool {
        let pane = |p: &ComputerUsePane| {
            (1..=2048).contains(&chars(&p.url))
                && !p.url.chars().any(char::is_whitespace)
                && (1..=128).contains(&chars(&p.name))
                && p.name.trim() == p.name
                && plain_line(&p.name)
        };
        pane(&self.panes.accessibility)
            && pane(&self.panes.screen_recording)
            && self
                .next_step
                .as_deref()
                .is_none_or(|s| (1..=1024).contains(&chars(s)))
            && self.checked_at <= crate::limits::MAX_SAFE_WIRE_INTEGER
            && self.grantee.as_ref().is_none_or(|g| {
                let id = &g.bundle_id;
                let mut segments = id.split('.');
                let valid_segment = |s: &str| {
                    !s.is_empty()
                        && s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
                        && s.as_bytes().last().is_some_and(u8::is_ascii_alphanumeric)
                        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                };
                id.len() <= 256
                    && segments.clone().count() >= 2
                    && segments.all(valid_segment)
                    && (1..=128).contains(&g.name.encode_utf16().count())
                    && plain_line(&g.name)
            })
            && self
                .helper_path
                .as_deref()
                .is_none_or(|s| (1..=4096).contains(&chars(s)) && plain_line(s))
            && self
                .show_in_finder_path
                .as_deref()
                .is_none_or(|s| (1..=4096).contains(&chars(s)) && plain_line(s))
            && self
                .diagnostic_reason
                .as_deref()
                .is_none_or(|s| (1..=1024).contains(&chars(s)) && plain_line(s))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Wire {
    platform: ComputerUsePlatform,
    state: ComputerUseReadiness,
    accessibility: ComputerUseGrant,
    screen_recording: ComputerUseGrant,
    /// Present, as a string or null (C5-38 review: the generated TypeScript requires it).
    #[serde(deserialize_with = "present_nullable")]
    next_step: Option<String>,
    panes: ComputerUsePanes,
    checked_at: u64,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    grantee: Option<ComputerUseGrantee>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    enabled: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    helper_source: Option<ComputerUseHelperSource>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    helper_path: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    show_in_finder_path: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    needs_restart: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    diagnostic_reason: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    driver_state: Option<ComputerUseDriverState>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    linux_session: Option<ComputerUseLinuxSession>,
}

impl Serialize for ComputerUsePermissions {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if !self.valid() {
            return Err(serde::ser::Error::custom(
                "invalid computer use permissions",
            ));
        }
        Wire {
            platform: self.platform.clone(),
            state: self.state.clone(),
            accessibility: self.accessibility.clone(),
            screen_recording: self.screen_recording.clone(),
            next_step: self.next_step.clone(),
            panes: self.panes.clone(),
            checked_at: self.checked_at,
            grantee: self.grantee.clone(),
            enabled: self.enabled,
            helper_source: self.helper_source.clone(),
            helper_path: self.helper_path.clone(),
            show_in_finder_path: self.show_in_finder_path.clone(),
            needs_restart: self.needs_restart,
            diagnostic_reason: self.diagnostic_reason.clone(),
            driver_state: self.driver_state.clone(),
            linux_session: self.linux_session.clone(),
        }
        .serialize(s)
    }
}

impl<'de> Deserialize<'de> for ComputerUsePermissions {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let bad = || serde::de::Error::custom("invalid computer use permissions");
        let w = Wire::deserialize(d).map_err(|_| bad())?;
        let v = Self {
            platform: w.platform,
            state: w.state,
            accessibility: w.accessibility,
            screen_recording: w.screen_recording,
            next_step: w.next_step,
            panes: w.panes,
            checked_at: w.checked_at,
            grantee: w.grantee,
            enabled: w.enabled,
            helper_source: w.helper_source,
            helper_path: w.helper_path,
            show_in_finder_path: w.show_in_finder_path,
            needs_restart: w.needs_restart,
            diagnostic_reason: w.diagnostic_reason,
            driver_state: w.driver_state,
            linux_session: w.linux_session,
        };
        if v.valid() { Ok(v) } else { Err(bad()) }
    }
}

/// An app name exactly as approved on the card.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComputerUseApp {
    #[serde(deserialize_with = "read_app")]
    #[schemars(
        length(min = 1, max = 256),
        regex(
            pattern = r"^[^\s\x00-\x1f\x7f-\x9f\u2028\u2029]([^\x00-\x1f\x7f-\x9f\u2028\u2029]*[^\s\x00-\x1f\x7f-\x9f\u2028\u2029])?$"
        )
    )]
    pub app: String,
}

pub(crate) fn read_app<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if valid_app(&s) {
        Ok(s)
    } else {
        Err(serde::de::Error::custom("invalid app"))
    }
}
fn valid_app(s: &str) -> bool {
    (1..=256).contains(&s.encode_utf16().count()) && s.trim() == s && plain_line(s)
}

/// Always-allowed apps for a thread, sorted by app name and unique.
#[derive(Debug, Clone, PartialEq, Eq, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ComputerUseApps {
    pub thread_id: crate::ThreadId,
    #[schemars(length(max = 256), extend("uniqueItems" = true))]
    pub apps: Vec<ComputerUseApp>,
}
impl<'de> Deserialize<'de> for ComputerUseApps {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Wire {
            thread_id: crate::ThreadId,
            apps: Vec<ComputerUseApp>,
        }
        let bad = || serde::de::Error::custom("invalid computer use apps");
        let w = Wire::deserialize(d).map_err(|_| bad())?;
        if w.apps.len() > 256 || w.apps.windows(2).any(|v| v[0].app >= v[1].app) {
            return Err(bad());
        }
        Ok(Self {
            thread_id: w.thread_id,
            apps: w.apps,
        })
    }
}

impl Serialize for ComputerUseApp {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if !valid_app(&self.app) {
            return Err(serde::ser::Error::custom("invalid computer use app"));
        }
        use serde::ser::SerializeStruct;
        let mut out = s.serialize_struct("ComputerUseApp", 1)?;
        out.serialize_field("app", &self.app)?;
        out.end()
    }
}
impl Serialize for ComputerUseApps {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if self.apps.len() > 256 || self.apps.windows(2).any(|v| v[0].app >= v[1].app) {
            return Err(serde::ser::Error::custom("invalid computer use apps"));
        }
        use serde::ser::SerializeStruct;
        let mut out = s.serialize_struct("ComputerUseApps", 2)?;
        out.serialize_field("threadId", &self.thread_id)?;
        out.serialize_field("apps", &self.apps)?;
        out.end()
    }
}

pub(crate) fn valid_control_reason(s: &str) -> bool {
    (1..=512).contains(&s.encode_utf16().count()) && s.trim() == s && plain_line(s)
}

pub(crate) fn read_control_reason_opt<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    let s = String::deserialize(d)?;
    if valid_control_reason(&s) {
        Ok(Some(s))
    } else {
        Err(serde::de::Error::custom("invalid computer use stop reason"))
    }
}

/// Host-wide computer-use emergency stop state broadcast to UI clients.
#[derive(Debug, Clone, Default, PartialEq, Eq, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ComputerUseControlState {
    pub emergency_stopped: bool,
    #[ts(optional)]
    #[schemars(
        with = "String",
        length(min = 1, max = 512),
        regex(pattern = r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]+$")
    )]
    pub reason: Option<String>,
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "u64", range(max = 9007199254740991u64))]
    pub stopped_at: Option<u64>,
}

impl ComputerUseControlState {
    fn valid(&self) -> bool {
        self.reason.as_deref().is_none_or(valid_control_reason)
            && self
                .stopped_at
                .is_none_or(|t| t <= crate::limits::MAX_SAFE_WIRE_INTEGER)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ControlStateWire {
    emergency_stopped: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_control_reason_opt"
    )]
    reason: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    stopped_at: Option<u64>,
}

impl Serialize for ComputerUseControlState {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if !self.valid() {
            return Err(serde::ser::Error::custom(
                "invalid computer use control state",
            ));
        }
        ControlStateWire {
            emergency_stopped: self.emergency_stopped,
            reason: self.reason.clone(),
            stopped_at: self.stopped_at,
        }
        .serialize(s)
    }
}

impl<'de> Deserialize<'de> for ComputerUseControlState {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let bad = || serde::de::Error::custom("invalid computer use control state");
        let w = ControlStateWire::deserialize(d).map_err(|_| bad())?;
        let state = Self {
            emergency_stopped: w.emergency_stopped,
            reason: w.reason,
            stopped_at: w.stopped_at,
        };
        if state.valid() { Ok(state) } else { Err(bad()) }
    }
}
