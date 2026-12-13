//! macOS Gatekeeper (`spctl`) assessment and caching, non-prompting Automation TCC
//! preflight, and Input Monitoring (`CGPreflightListenEventAccess`) checks.

use super::signature::{
    BundleTrustMode, CodeSignatureInfo, GOAT_DEVELOPER_ID_TEAM, is_dev_goat_bundle_id,
    is_release_or_nightly_goat_bundle_id, is_valid_cdhash,
};
#[cfg(target_os = "macos")]
use super::signature::{TOOL_TIMEOUT, run_bounded};

pub const ENFORCE_GATEKEEPER_ENV: &str = "GOAT2_CUA_ENFORCE_GATEKEEPER";
pub const AUTOMATION_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Automation";
pub const AUTOMATION_SETTINGS_PANE: &str = "Automation";

/// The Privacy & Security pane that holds the grant computer use needs to control other apps
/// (Part 90 G-08). macOS 27.0 renamed Accessibility to "Device Control and Data Access"; macOS 27.3
/// split it, and apps that control other apps through `AXUIElement` now need "System & App
/// Protection Override" while Accessibility is for assistive technology. On 27.3 the old
/// `Privacy_Accessibility` link opens the wrong list and the app is added by hand with +, so the
/// pane opens at Privacy & Security and the name tells the person where to go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacosTccPaneKind {
    /// macOS 26 and earlier, or an unknown version: "Accessibility".
    LegacyAccessibility,
    /// macOS 27.0 through 27.2.
    DeviceControlAndDataAccess,
    /// macOS 27.3 and later.
    SystemAndAppProtection,
}

impl MacosTccPaneKind {
    pub fn for_version(version: Option<(u32, u32)>) -> Self {
        match version {
            Some((major, minor)) if major > 27 || (major == 27 && minor >= 3) => {
                Self::SystemAndAppProtection
            }
            Some((27, _)) => Self::DeviceControlAndDataAccess,
            _ => Self::LegacyAccessibility,
        }
    }

    /// The pane for the macOS this host runs.
    pub fn current() -> Self {
        Self::for_version(current_macos_version())
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::LegacyAccessibility => "Accessibility",
            Self::DeviceControlAndDataAccess => "Device Control and Data Access",
            Self::SystemAndAppProtection => "System & App Protection Override",
        }
    }

    pub fn settings_url(self) -> &'static str {
        match self {
            Self::LegacyAccessibility | Self::DeviceControlAndDataAccess => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
            }
            Self::SystemAndAppProtection => {
                "x-apple.systempreferences:com.apple.preference.security"
            }
        }
    }
}

/// Parses a macOS product version (`27.3`, `27.3.1`, `26`) into major and minor.
pub fn parse_macos_product_version(raw: &str) -> Option<(u32, u32)> {
    let mut parts = raw.trim().split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = match parts.next() {
        Some(m) => m.parse().ok()?,
        None => 0,
    };
    Some((major, minor))
}

/// The running macOS version from the public `kern.osproductversion` sysctl (read once); None off
/// macOS or when it cannot be read.
pub fn current_macos_version() -> Option<(u32, u32)> {
    #[cfg(target_os = "macos")]
    {
        static VERSION: std::sync::OnceLock<Option<(u32, u32)>> = std::sync::OnceLock::new();
        *VERSION.get_or_init(|| {
            let mut buf = [0u8; 64];
            let mut len = buf.len();
            // SAFETY: the name is NUL-terminated, buf and len describe a writable buffer, and no new
            // value is passed.
            let rc = unsafe {
                libc::sysctlbyname(
                    c"kern.osproductversion".as_ptr(),
                    buf.as_mut_ptr().cast(),
                    &mut len,
                    std::ptr::null_mut(),
                    0,
                )
            };
            if rc != 0 {
                return None;
            }
            let text = buf.get(..len)?;
            let text = text.split(|b| *b == 0).next()?;
            parse_macos_product_version(std::str::from_utf8(text).ok()?)
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GatekeeperPolicy {
    Advisory,
    EnforceRelease,
}
impl GatekeeperPolicy {
    pub fn from_env() -> Self {
        if std::env::var(ENFORCE_GATEKEEPER_ENV).ok().is_some_and(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        }) {
            Self::EnforceRelease
        } else {
            Self::Advisory
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GatekeeperAssessment {
    Accepted {
        source: Option<String>,
    },
    SkippedAdHocDev,
    /// Non-blocking advisory for locally Developer ID-signed unnotarized bundles under
    /// [GatekeeperPolicy::Advisory] (or `.dev` bundles). Kept distinct from hard `Rejected`.
    Advisory {
        reason: String,
    },
    Rejected {
        reason: String,
    },
    Unavailable {
        reason: String,
    },
}
impl GatekeeperAssessment {
    pub fn is_blocking(&self, bundle_id: &str, policy: GatekeeperPolicy) -> bool {
        policy == GatekeeperPolicy::EnforceRelease
            && is_release_or_nightly_goat_bundle_id(bundle_id)
            && matches!(self, Self::Rejected { .. })
    }
    pub fn diagnostic_note(&self, bundle_id: &str) -> Option<String> {
        match self {
            Self::Advisory { reason } => Some(format!(
                "Gatekeeper advisory (local Developer ID unnotarized) for {bundle_id}: {}",
                reason.split_whitespace().collect::<Vec<_>>().join(" ")
            )),
            Self::Rejected { reason } => Some(format!(
                "Gatekeeper rejected {bundle_id}: {}",
                reason.split_whitespace().collect::<Vec<_>>().join(" ")
            )),
            _ => None,
        }
    }
    /// Separates non-blocking local Developer ID unnotarized diagnostics into
    /// [GatekeeperAssessment::Advisory] when `policy` does not enforce notarization for this
    /// bundle (`DF-701`).
    pub fn classify_for_policy(self, info: &CodeSignatureInfo, policy: GatekeeperPolicy) -> Self {
        match self {
            Self::Rejected { reason }
                if (info.team_id.as_deref() == Some(GOAT_DEVELOPER_ID_TEAM)
                    && reason.to_ascii_lowercase().contains("unnotarized")
                    && (policy == GatekeeperPolicy::Advisory
                        || is_dev_goat_bundle_id(&info.bundle_id)))
                    // A maintainer's own Dev build (Apple Development or an unnotarized Developer
                    // ID) is never notarized; Gatekeeper's verdict on it is only a diagnostic.
                    || (is_dev_goat_bundle_id(&info.bundle_id) && info.team_id.is_some()) =>
            {
                Self::Advisory { reason }
            }
            other => other,
        }
    }
}
pub fn parse_spctl_assessment(stdout: &str, stderr: &str, success: bool) -> GatekeeperAssessment {
    let lines: Vec<&str> = stderr
        .lines()
        .chain(stdout.lines())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if success {
        GatekeeperAssessment::Accepted {
            source: lines
                .into_iter()
                .filter_map(|line| line.strip_prefix("source="))
                .next()
                .map(str::to_owned),
        }
    } else {
        let reason = if lines.is_empty() {
            "assessment failed".to_owned()
        } else {
            lines.into_iter().take(3).collect::<Vec<_>>().join(" ")
        };
        GatekeeperAssessment::Rejected { reason }
    }
}

/// Process-local cache for `spctl` Gatekeeper assessments keyed by `(cdhash, policy)` plus
/// once-per-`(cdhash, process)` warning deduplication (`DF-102`).
#[derive(Debug, Default)]
pub struct SpctlAssessmentCache {
    entries: std::collections::HashMap<(String, GatekeeperPolicy), GatekeeperAssessment>,
    warned: std::collections::HashSet<(String, u32)>,
}

impl SpctlAssessmentCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, cdhash: &str, policy: GatekeeperPolicy) -> Option<GatekeeperAssessment> {
        self.entries.get(&(cdhash.to_owned(), policy)).cloned()
    }

    pub fn insert(
        &mut self,
        cdhash: &str,
        policy: GatekeeperPolicy,
        assessment: GatekeeperAssessment,
    ) {
        if !matches!(assessment, GatekeeperAssessment::Unavailable { .. })
            && is_valid_cdhash(cdhash)
        {
            if self.entries.len() >= 128 {
                self.entries.clear();
            }
            self.entries.insert((cdhash.to_owned(), policy), assessment);
        }
    }

    /// Returns a cached definitive assessment for `(cdhash, policy)` or runs `assess` once.
    pub fn get_or_assess<F>(
        &mut self,
        cdhash: &str,
        policy: GatekeeperPolicy,
        assess: F,
    ) -> GatekeeperAssessment
    where
        F: FnOnce() -> GatekeeperAssessment,
    {
        if let Some(cached) = self.get(cdhash, policy) {
            return cached;
        }
        let result = assess();
        self.insert(cdhash, policy, result.clone());
        result
    }

    /// Returns `true` only on the first call for `(cdhash, pid)` in this process.
    pub fn record_warn_once(&mut self, cdhash: &str, pid: u32) -> bool {
        if self.warned.len() >= 256 {
            self.warned.clear();
        }
        self.warned.insert((cdhash.to_owned(), pid))
    }
}

static SPCTL_CACHE: std::sync::LazyLock<std::sync::Mutex<SpctlAssessmentCache>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(SpctlAssessmentCache::new()));

/// Rate-limits Gatekeeper rejection/advisory logs to once per `(cdhash, process)` (`DF-102`).
pub fn should_log_gatekeeper_warning(cdhash: &str) -> bool {
    let mut cache = SPCTL_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.record_warn_once(cdhash, std::process::id())
}

pub fn assess_gatekeeper(
    app: &std::path::Path,
    info: &CodeSignatureInfo,
    mode: BundleTrustMode,
) -> GatekeeperAssessment {
    assess_gatekeeper_with_policy(app, info, mode, GatekeeperPolicy::from_env())
}

pub fn assess_gatekeeper_with_policy(
    app: &std::path::Path,
    info: &CodeSignatureInfo,
    mode: BundleTrustMode,
    policy: GatekeeperPolicy,
) -> GatekeeperAssessment {
    if mode == BundleTrustMode::AllowAdHocDevOnly
        && is_dev_goat_bundle_id(&info.bundle_id)
        && info.team_id.is_none()
    {
        return GatekeeperAssessment::SkippedAdHocDev;
    }
    if is_valid_cdhash(&info.cdhash) {
        let cached = SPCTL_CACHE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&info.cdhash, policy);
        if let Some(hit) = cached {
            return hit;
        }
    }
    #[cfg(target_os = "macos")]
    let raw = match run_bounded(
        std::process::Command::new("/usr/sbin/spctl")
            .args(["--assess", "--type", "execute", "--verbose=4"])
            .arg(app),
        TOOL_TIMEOUT,
    ) {
        Some(out) => parse_spctl_assessment(
            &String::from_utf8_lossy(&out.stdout),
            &String::from_utf8_lossy(&out.stderr),
            out.status.success(),
        ),
        None => GatekeeperAssessment::Unavailable {
            reason: "spctl timed out or could not start".into(),
        },
    };
    #[cfg(not(target_os = "macos"))]
    let raw = {
        let _ = app;
        GatekeeperAssessment::Unavailable {
            reason: "Gatekeeper assessment is macOS only".into(),
        }
    };
    let assessment = raw.classify_for_policy(info, policy);
    SPCTL_CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(&info.cdhash, policy, assessment.clone());
    assessment
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomationGrantStatus {
    Granted,
    Denied,
    NotDetermined,
    AppNotRunning,
    Unknown,
    /// The host's check is still running past its soft deadline; nothing was read yet.
    Pending,
    /// The host's check ran past its hard deadline without answering; the grant is unknown.
    TimedOut,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationTargetStatus {
    pub bundle_id: String,
    pub status: AutomationGrantStatus,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationDiagnostics {
    pub status: AutomationGrantStatus,
    #[serde(default)]
    pub targets: Vec<AutomationTargetStatus>,
    #[serde(default = "default_automation_pane")]
    pub settings_pane: String,
    #[serde(default = "default_automation_url")]
    pub settings_url: String,
    /// How long the check had run when it answered [AutomationGrantStatus::Pending] or
    /// [AutomationGrantStatus::TimedOut].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waited_ms: Option<u64>,
}
fn default_automation_pane() -> String {
    AUTOMATION_SETTINGS_PANE.into()
}
fn default_automation_url() -> String {
    AUTOMATION_SETTINGS_URL.into()
}
impl Default for AutomationDiagnostics {
    fn default() -> Self {
        Self {
            status: AutomationGrantStatus::Unknown,
            targets: Vec::new(),
            settings_pane: default_automation_pane(),
            settings_url: default_automation_url(),
            waited_ms: None,
        }
    }
}
impl AutomationDiagnostics {
    /// A check still running after `waited`: never a grant.
    pub fn pending(waited: std::time::Duration) -> Self {
        Self::unanswered(AutomationGrantStatus::Pending, waited)
    }
    /// A check that did not answer within `after`: never a grant.
    pub fn timed_out(after: std::time::Duration) -> Self {
        Self::unanswered(AutomationGrantStatus::TimedOut, after)
    }
    fn unanswered(status: AutomationGrantStatus, waited: std::time::Duration) -> Self {
        Self {
            status,
            waited_ms: Some(u64::try_from(waited.as_millis()).unwrap_or(u64::MAX)),
            ..Self::default()
        }
    }
    pub fn from_targets(targets: Vec<AutomationTargetStatus>) -> Self {
        use AutomationGrantStatus::*;
        let status = [Denied, Granted, NotDetermined, AppNotRunning]
            .into_iter()
            .find(|s| targets.iter().any(|t| t.status == *s))
            .unwrap_or(Unknown);
        Self {
            status,
            targets,
            ..Self::default()
        }
    }
    pub fn diagnostic_note(&self, app_name: &str) -> Option<String> {
        let waited_s = self.waited_ms.unwrap_or(0) / 1000;
        match self.status {
            AutomationGrantStatus::Pending => {
                return Some(format!(
                    "The Automation permission check for {app_name} is still running after {waited_s}s; its status is unknown until it answers."
                ));
            }
            AutomationGrantStatus::TimedOut => {
                return Some(format!(
                    "The Automation permission check for {app_name} did not answer within {waited_s}s; its status is unknown."
                ));
            }
            _ => {}
        }
        if self.status != AutomationGrantStatus::Denied {
            return None;
        }
        let ids = self
            .targets
            .iter()
            .filter(|t| t.status == AutomationGrantStatus::Denied)
            .map(|t| t.bundle_id.as_str())
            .collect::<Vec<_>>();
        let targets = if ids.is_empty() {
            String::new()
        } else {
            format!(" for {}", ids.join(", "))
        };
        Some(format!(
            "Allow {app_name} automation{targets} in System Settings > Privacy & Security > Automation."
        ))
    }
}
pub fn automation_status_from_osstatus(code: i32) -> AutomationGrantStatus {
    match code {
        0 => AutomationGrantStatus::Granted,
        -1743 => AutomationGrantStatus::Denied,
        -1744 => AutomationGrantStatus::NotDetermined,
        -600 => AutomationGrantStatus::AppNotRunning,
        _ => AutomationGrantStatus::Unknown,
    }
}
pub fn probe_automation_tcc(target_bundle_id: &str) -> AutomationGrantStatus {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::c_void;
        #[repr(C)]
        struct AEDesc {
            descriptor_type: u32,
            data_handle: *mut c_void,
        }
        #[link(name = "CoreServices", kind = "framework")]
        unsafe extern "C" {
            fn AECreateDesc(kind: u32, data: *const c_void, size: isize, desc: *mut AEDesc) -> i32;
            fn AEDisposeDesc(desc: *mut AEDesc) -> i32;
            fn AEDeterminePermissionToAutomateTarget(
                target: *const AEDesc,
                event_class: u32,
                event_id: u32,
                ask: u8,
            ) -> i32;
        }
        if target_bundle_id.is_empty() || !target_bundle_id.is_ascii() {
            return AutomationGrantStatus::Unknown;
        }
        let bytes = target_bundle_id.as_bytes();
        let mut desc = AEDesc {
            descriptor_type: 0,
            data_handle: std::ptr::null_mut(),
        };
        // AEDesc is initialized by AECreateDesc and disposed exactly once on success.
        unsafe {
            if AECreateDesc(
                0x62756e64,
                bytes.as_ptr().cast(),
                bytes.len() as isize,
                &mut desc,
            ) != 0
            {
                return AutomationGrantStatus::Unknown;
            }
            let result = AEDeterminePermissionToAutomateTarget(&desc, 0x2a2a2a2a, 0x2a2a2a2a, 0);
            AEDisposeDesc(&mut desc);
            automation_status_from_osstatus(result)
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = target_bundle_id;
        AutomationGrantStatus::Unknown
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionDiagnostics {
    pub accessibility: bool,
    pub screen_recording: bool,
    pub automation: AutomationDiagnostics,
    pub gatekeeper: Option<GatekeeperAssessment>,
}

#[cfg(target_os = "macos")]
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    /// CoreGraphics read-only preflight for Input Monitoring (`ListenEvent` TCC service).
    /// Never raises a system permission prompt.
    fn CGPreflightListenEventAccess() -> bool;
}

/// Whether macOS Input Monitoring (`CGPreflightListenEventAccess`) is granted to this process.
/// Read-only preflight that never prompts; returns `true` on non-macOS platforms.
pub fn input_monitoring_granted() -> bool {
    #[cfg(target_os = "macos")]
    {
        // SAFETY: read-only TCC preflight query with no arguments; never prompts.
        unsafe { CGPreflightListenEventAccess() }
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

/// Non-blocking guidance surfaced when macOS Input Monitoring is missing (physical Esc tap needs it).
pub fn input_monitoring_warning(app_name: &str) -> String {
    format!(
        "Physical Esc emergency stop needs Input Monitoring: open System Settings > Privacy & Security > Input Monitoring and turn on {app_name}."
    )
}
