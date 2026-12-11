use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::{
    DeviceClass, Orientation, PhysicalIosError, TextInputStrategy, is_bundle_blocked,
    transform_hid_point, validate_bundle_id,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenGeometry {
    pub width: u32,
    pub height: u32,
    pub point_width: f64,
    pub point_height: f64,
    pub scale: f64,
    pub scale_estimated: bool,
    pub orientation: Orientation,
    pub device_class: DeviceClass,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenDiff {
    pub changed: bool,
    pub diff_ratio: f64,
    pub previous_observation_id: Option<String>,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ElementSource {
    Ocr,
    Ax,
    Matched,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NormalizedBox {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}
impl NormalizedBox {
    pub fn validate(&self) -> Result<(), PhysicalIosError> {
        if [self.x, self.y, self.width, self.height]
            .iter()
            .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
            && self.x + self.width <= 1.0
            && self.y + self.height <= 1.0
        {
            Ok(())
        } else {
            Err(PhysicalIosError::InvalidInput(
                "invalid normalized box".into(),
            ))
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObservedElement {
    pub ref_id: String,
    pub label: String,
    pub text: Option<String>,
    pub role: Option<String>,
    pub bbox: NormalizedBox,
    pub center: [f64; 2],
    pub source: ElementSource,
    pub confidence: Option<f32>,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ObserveOptions {
    pub include_image: bool,
    pub include_grid: bool,
    pub include_ocr: bool,
    pub include_ax: bool,
    pub ax_include_frames: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObserveResult {
    pub observation_id: String,
    pub geometry: ScreenGeometry,
    pub screen_diff: ScreenDiff,
    pub elements: Vec<ObservedElement>,
    pub ocr_available: bool,
    pub incoming_call_detected: bool,
    pub top_banner_detected: bool,
    pub foreground_bundle_id: Option<String>,
    pub locked: bool,
    pub image_png_base64: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitStableOptions {
    pub stable_ms: u64,
    pub timeout_ms: u64,
    pub diff_threshold: f64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitStableResult {
    pub settled: bool,
    pub elapsed_ms: u64,
    pub frames_checked: u32,
    pub final_diff_ratio: f64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitAuthOptions {
    pub timeout_ms: u64,
    pub status_bar_fraction: f64,
    pub diff_threshold: f64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitAuthResult {
    pub settled: bool,
    pub elapsed_ms: u64,
    pub locked: bool,
    pub non_status_bar_diff_ratio: f64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledAppInfo {
    pub bundle_id: String,
    pub name: String,
    pub version: Option<String>,
    pub blocked: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpringBoardIconState {
    pub pages: serde_json::Value,
    pub dock: serde_json::Value,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PhysicalInputCommand {
    Tap {
        x: f64,
        y: f64,
    },
    TapRef {
        ref_id: String,
    },
    Swipe {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        duration_ms: u64,
    },
    TypeText {
        text: String,
        strategy: Option<TextInputStrategy>,
    },
    KeyPress {
        key: String,
        modifiers: Vec<String>,
    },
    Button {
        name: String,
    },
    LaunchApp {
        bundle_id: String,
    },
    AxPress {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ref_id: Option<String>,
    },
}

/// Low-latency 60Hz interactive physical iOS touch phase delivered over `/input` WS.
///
/// Coordinates `x` and `y` are normalized `[0.0, 1.0]` screen coordinates matching
/// [`PhysicalInputCommand::Tap`] and [`PhysicalInputCommand::Swipe`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PhysicalLiveTouchEvent {
    TouchBegin {
        #[serde(default, alias = "contact_id")]
        contact_id: u8,
        x: f64,
        y: f64,
        #[serde(default)]
        orientation: Option<Orientation>,
        #[serde(default)]
        edge: Option<String>,
    },
    TouchMove {
        #[serde(default, alias = "contact_id")]
        contact_id: u8,
        x: f64,
        y: f64,
        #[serde(default)]
        orientation: Option<Orientation>,
    },
    TouchEnd {
        #[serde(default, alias = "contact_id")]
        contact_id: u8,
        x: f64,
        y: f64,
        #[serde(default)]
        orientation: Option<Orientation>,
    },
    TouchCancel {
        #[serde(default, alias = "contact_id")]
        contact_id: u8,
    },
}

impl PhysicalLiveTouchEvent {
    pub fn contact_id(&self) -> u8 {
        match self {
            Self::TouchBegin { contact_id, .. }
            | Self::TouchMove { contact_id, .. }
            | Self::TouchEnd { contact_id, .. }
            | Self::TouchCancel { contact_id } => *contact_id,
        }
    }

    pub const fn phase(&self) -> &'static str {
        match self {
            Self::TouchBegin { .. } => "touchBegin",
            Self::TouchMove { .. } => "touchMove",
            Self::TouchEnd { .. } => "touchEnd",
            Self::TouchCancel { .. } => "touchCancel",
        }
    }

    pub const fn orientation(&self) -> Option<Orientation> {
        match self {
            Self::TouchBegin { orientation, .. }
            | Self::TouchMove { orientation, .. }
            | Self::TouchEnd { orientation, .. } => *orientation,
            Self::TouchCancel { .. } => None,
        }
    }

    pub fn validate(&self) -> Result<(), PhysicalIosError> {
        match self {
            Self::TouchBegin { x, y, edge, .. } => {
                transform_hid_point(*x, *y, Orientation::Portrait)?;
                if let Some(edge_name) = edge.as_deref()
                    && !matches!(
                        edge_name.trim().to_ascii_lowercase().as_str(),
                        "" | "none" | "top" | "left" | "bottom" | "right"
                    )
                {
                    return Err(PhysicalIosError::InvalidInput(
                        "invalid live touch edge".into(),
                    ));
                }
                Ok(())
            }
            Self::TouchMove { x, y, .. } | Self::TouchEnd { x, y, .. } => {
                transform_hid_point(*x, *y, Orientation::Portrait)?;
                Ok(())
            }
            Self::TouchCancel { .. } => Ok(()),
        }
    }
}

/// Normalize DOM/camelCase hardware and iOS edge-gesture button names to canonical tokens.
pub fn normalize_physical_button_name(raw: &str) -> Option<&'static str> {
    let compact: String = raw
        .trim()
        .chars()
        .filter(|c| !matches!(c, ' ' | '\t' | '\n' | '\r' | '_' | '-'))
        .map(|c| c.to_ascii_lowercase())
        .collect();
    match compact.as_str() {
        "home" | "homebutton" | "apphome" => Some("home"),
        "lock" | "power" | "sleep" | "lockscreen" => Some("lock"),
        "volumeup" | "audiovolumeup" => Some("volume-up"),
        "volumedown" | "audiovolumedown" => Some("volume-down"),
        "mute" | "volumemute" | "audiovolumemute" => Some("mute"),
        "siri" => Some("siri"),
        "appswitcher" | "switcher" | "recents" | "multitasking" => Some("app-switcher"),
        "controlcenter" => Some("control-center"),
        "notificationcenter" | "notifications" => Some("notification-center"),
        _ => None,
    }
}
fn yes() -> bool {
    true
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhysicalActionRequest {
    pub command: PhysicalInputCommand,
    pub expected_observation_id: Option<String>,
    pub control_lease_id: Option<String>,
    #[serde(default = "yes")]
    pub call_guard: bool,
    #[serde(default = "yes")]
    pub banner_guard: bool,
    #[serde(default)]
    pub observe_after: bool,
    #[serde(default = "yes")]
    pub settle_before_observe: bool,
    pub observe_options: Option<ObserveOptions>,
    /// Screen orientation the normalized coordinates refer to; defaults to the orientation of
    /// the last observation (portrait when there is none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orientation: Option<Orientation>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhysicalActionResult {
    pub action_applied: bool,
    pub banner_dismissed: bool,
    pub text_strategy: Option<TextInputStrategy>,
    pub observation: Option<ObserveResult>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlLockLease {
    pub udid: String,
    pub owner_id: String,
    pub lease_id: String,
    pub ttl_secs: u64,
    pub expires_at_ms: u64,
}
pub const DEFAULT_CONTROL_LOCK_TTL: Duration = Duration::from_secs(60);
pub const MAX_CONTROL_LOCK_TTL: Duration = Duration::from_secs(300);
#[derive(Default)]
pub struct ControlLockTable {
    leases: HashMap<String, (ControlLockLease, Instant)>,
}
impl ControlLockTable {
    pub fn acquire_at(
        &mut self,
        udid: &str,
        owner_id: &str,
        ttl_secs: u64,
        now: Instant,
    ) -> Result<ControlLockLease, PhysicalIosError> {
        if udid.is_empty() || owner_id.is_empty() {
            return Err(PhysicalIosError::InvalidInput("empty lock identity".into()));
        }
        self.expire(udid, now);
        if self
            .leases
            .get(udid)
            .is_some_and(|(l, _)| l.owner_id != owner_id)
        {
            return Err(PhysicalIosError::ControlLockHeld);
        }
        let ttl_secs = if ttl_secs == 0 {
            DEFAULT_CONTROL_LOCK_TTL.as_secs()
        } else {
            ttl_secs.min(MAX_CONTROL_LOCK_TTL.as_secs())
        };
        let lease_id = self.leases.get(udid).map_or_else(
            || uuid::Uuid::new_v4().to_string(),
            |(l, _)| l.lease_id.clone(),
        );
        let expires_at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .min(u64::MAX as u128) as u64
            + ttl_secs * 1000;
        let lease = ControlLockLease {
            udid: udid.into(),
            owner_id: owner_id.into(),
            lease_id,
            ttl_secs,
            expires_at_ms,
        };
        self.leases.insert(
            udid.into(),
            (lease.clone(), now + Duration::from_secs(ttl_secs)),
        );
        Ok(lease)
    }
    fn expire(&mut self, udid: &str, now: Instant) {
        if self
            .leases
            .get(udid)
            .is_some_and(|(_, expiry)| now >= *expiry)
        {
            self.leases.remove(udid);
        }
    }
    pub fn verify_holder_at(
        &mut self,
        udid: &str,
        owner_id: &str,
        lease_id: Option<&str>,
        now: Instant,
    ) -> Result<(), PhysicalIosError> {
        self.expire(udid, now);
        if self.leases.get(udid).is_some_and(|(l, _)| {
            l.owner_id != owner_id || lease_id.is_some_and(|id| id != l.lease_id.as_str())
        }) {
            Err(PhysicalIosError::ControlLockHeld)
        } else {
            Ok(())
        }
    }
    pub fn release_at(
        &mut self,
        udid: &str,
        owner_id: &str,
        lease_id: &str,
        now: Instant,
    ) -> Result<(), PhysicalIosError> {
        self.expire(udid, now);
        if self
            .leases
            .get(udid)
            .is_some_and(|(l, _)| l.owner_id != owner_id || l.lease_id != lease_id)
        {
            return Err(PhysicalIosError::ControlLockHeld);
        }
        self.leases.remove(udid);
        Ok(())
    }
    pub fn revoke_udid(&mut self, udid: &str) {
        self.leases.remove(udid);
    }
}
pub fn is_top_banner_tap(y: f64) -> bool {
    y < 0.16
}
/// The observation an action was authorized against: its id and its elements, which a backend
/// that acts by element ref uses to check a ref still names the element the caller chose.
#[derive(Debug, Clone)]
pub struct AuthorizedObservation {
    pub observation_id: String,
    pub elements: Vec<ObservedElement>,
}
impl From<&ObserveResult> for AuthorizedObservation {
    fn from(observation: &ObserveResult) -> Self {
        Self {
            observation_id: observation.observation_id.clone(),
            elements: observation.elements.clone(),
        }
    }
}
pub fn resolve_element_ref<'a>(
    obs: &'a ObserveResult,
    ref_id: &str,
) -> Result<&'a ObservedElement, PhysicalIosError> {
    obs.elements
        .iter()
        .find(|e| e.ref_id == ref_id)
        .ok_or_else(|| PhysicalIosError::InvalidInput("element ref not found".into()))
}
/// An element's name as an `ax_press` by label selects it: the label, or the text when the
/// label is empty.
pub fn ax_element_name(element: &ObservedElement) -> &str {
    if element.label.trim().is_empty() {
        element.text.as_deref().unwrap_or_default()
    } else {
        element.label.as_str()
    }
}
/// The element an `ax_press` by label or index selects in an observation, matching the Python
/// sidecar: the first element at `index` (in observed order) or whose name equals `label`,
/// trimmed and case-insensitively. The name is the label, or the text when the label is empty
/// (observations never carry a secure field's value).
pub fn ax_press_target<'a>(
    elements: &'a [ObservedElement],
    label: Option<&str>,
    index: Option<usize>,
) -> Option<&'a ObservedElement> {
    let wanted = label
        .map(|label| label.trim().to_lowercase())
        .filter(|label| !label.is_empty());
    elements.iter().enumerate().find_map(|(position, element)| {
        let selected = index == Some(position)
            || wanted
                .as_deref()
                .is_some_and(|wanted| ax_element_name(element).trim().to_lowercase() == wanted);
        selected.then_some(element)
    })
}
pub fn resolve_action_command(
    mut command: PhysicalInputCommand,
    obs: Option<&ObserveResult>,
    block_sensitive_apps: bool,
    extra_blocked: &[String],
) -> Result<PhysicalInputCommand, PhysicalIosError> {
    if let PhysicalInputCommand::TapRef { ref_id } = &command {
        let observation = obs.ok_or(PhysicalIosError::StaleScreen)?;
        let element = resolve_element_ref(observation, ref_id)?;
        if element.bbox.width <= 0.0 || element.bbox.height <= 0.0 {
            return Err(PhysicalIosError::InvalidInput(
                "element ref has no bounding box; use ax_press or observe with axIncludeFrames"
                    .into(),
            ));
        }
        command = PhysicalInputCommand::Tap {
            x: element.center[0],
            y: element.center[1],
        };
    } else if let PhysicalInputCommand::AxPress {
        label,
        index,
        ref_id,
    } = &mut command
        && label.as_deref().is_none_or(|s| s.trim().is_empty())
        && index.is_none()
    {
        let Some(ref_id_str) = ref_id.as_deref() else {
            return Err(PhysicalIosError::InvalidInput(
                "ax_press requires label, index, or refId".into(),
            ));
        };
        let observation = obs.ok_or(PhysicalIosError::StaleScreen)?;
        let element = resolve_element_ref(observation, ref_id_str)?;
        if element.label.trim().is_empty() {
            return Err(PhysicalIosError::InvalidInput(
                "element ref has empty accessibility label".into(),
            ));
        }
        *label = Some(element.label.clone());
    } else if let PhysicalInputCommand::AxPress {
        label,
        index,
        ref_id,
    } = &mut command
        && ref_id.is_none()
        && let Some(observation) = obs
        && let Some(element) = ax_press_target(&observation.elements, label.as_deref(), *index)
    {
        // Bind a label or index press to the element in the observation the caller authorized,
        // so a backend that presses by ref (native) acts on that screen. The Python sidecar still
        // matches the label or index itself.
        *ref_id = Some(element.ref_id.clone());
    }
    match &mut command {
        PhysicalInputCommand::Tap { x, y } => {
            transform_hid_point(*x, *y, Orientation::Portrait)?;
        }
        PhysicalInputCommand::Swipe { x1, y1, x2, y2, .. } => {
            transform_hid_point(*x1, *y1, Orientation::Portrait)?;
            transform_hid_point(*x2, *y2, Orientation::Portrait)?;
        }
        PhysicalInputCommand::Button { name } => {
            let canonical = normalize_physical_button_name(name)
                .ok_or_else(|| PhysicalIosError::InvalidInput("unsupported button".into()))?;
            *name = canonical.to_owned();
        }
        PhysicalInputCommand::LaunchApp { bundle_id } => {
            validate_bundle_id(bundle_id)?;
            if block_sensitive_apps && is_bundle_blocked(bundle_id, extra_blocked) {
                return Err(PhysicalIosError::BlockedBundle);
            }
        }
        _ => {}
    }
    Ok(command)
}
pub fn annotate_installed_apps(
    apps: Vec<InstalledAppInfo>,
    extra_blocked: &[String],
) -> Vec<InstalledAppInfo> {
    annotate_installed_apps_with_policy(apps, extra_blocked, true)
}
pub fn annotate_installed_apps_with_policy(
    mut apps: Vec<InstalledAppInfo>,
    extra_blocked: &[String],
    block_sensitive_apps: bool,
) -> Vec<InstalledAppInfo> {
    for app in &mut apps {
        app.blocked = block_sensitive_apps && is_bundle_blocked(&app.bundle_id, extra_blocked);
    }
    apps
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lock_expiry_renewal_and_revocation() {
        let now = Instant::now();
        let mut table = ControlLockTable::default();
        let first = table.acquire_at("a", "alice", 10, now).unwrap();
        assert!(matches!(
            table.acquire_at("a", "bob", 10, now),
            Err(PhysicalIosError::ControlLockHeld)
        ));
        let renewed = table
            .acquire_at("a", "alice", 20, now + Duration::from_secs(5))
            .unwrap();
        assert_eq!(first.lease_id, renewed.lease_id);
        assert!(
            table
                .verify_holder_at("a", "bob", None, now + Duration::from_secs(11))
                .is_err()
        );
        assert!(
            table
                .verify_holder_at("a", "bob", None, now + Duration::from_secs(25))
                .is_ok()
        );
        table
            .acquire_at("a", "bob", 10, now + Duration::from_secs(25))
            .unwrap();
        table.revoke_udid("a");
        assert!(
            table
                .acquire_at("a", "alice", 10, now + Duration::from_secs(25))
                .is_ok()
        );
    }

    #[test]
    fn observe_options_defaults_when_fields_omitted() {
        let empty: ObserveOptions = serde_json::from_str("{}").expect("empty object must parse");
        assert!(!empty.include_image);
        assert!(!empty.include_grid);
        assert!(!empty.include_ocr);
        assert!(!empty.include_ax);
        assert!(!empty.ax_include_frames);

        let partial: ObserveOptions =
            serde_json::from_str(r#"{"includeImage":true,"includeOcr":true}"#)
                .expect("partial ObserveOptions without includeGrid must parse");
        assert!(partial.include_image);
        assert!(partial.include_ocr);
        assert!(!partial.include_grid);
        assert!(!partial.include_ax);
        assert!(!partial.ax_include_frames);
    }
}
