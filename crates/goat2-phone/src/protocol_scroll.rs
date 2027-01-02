//! Scroll-until-visible contracts, lightweight foreground probes, keyboard compaction summaries,
//! and screen recording payloads for the standalone `agent-iphone` sidecar protocol.

use serde::{Deserialize, Serialize};

use crate::protocol::{BoundingBox, PhoneError, SwipeMotion};

/// Default maximum swipes before terminating a `scroll_until_visible` search.
pub const DEFAULT_SCROLL_MAX_SWIPES: u32 = 12;

/// Hard upper bound on swipes per `scroll_until_visible` call.
pub const MAX_SCROLL_SWIPES: u32 = 50;

/// Default fraction of the usable scroll corridor traversed per swipe (`65%`).
pub const DEFAULT_SCROLL_STEP_RATIO: f64 = 0.65;

/// Default grace period (ms) to wait once when a loading spinner is visible before declaring edge.
pub const DEFAULT_SCROLL_SPINNER_GRACE_MS: u64 = 600;

/// Default minimum visible area ratio (`0.50`) required to treat a target as comfortably visible.
pub const DEFAULT_SCROLL_MIN_VISIBLE_RATIO: f64 = 0.50;

/// Typed error code emitted when `scroll_until_visible` stalls while the matched element remains
/// obscured by the on-screen keyboard below `min_visible_ratio`.
pub const KEYBOARD_OCCLUDES_TARGET_CODE: &str = "keyboard_occludes_target";

/// Semantic content-discovery scroll direction.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrollDirection {
    /// Reveal content further down the page (finger drags upward).
    #[default]
    Down,
    /// Reveal content further up the page (finger drags downward).
    Up,
    /// Reveal content further right (finger drags leftward).
    Right,
    /// Reveal content further left (finger drags rightward).
    Left,
}

impl ScrollDirection {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Down => "down",
            Self::Up => "up",
            Self::Right => "right",
            Self::Left => "left",
        }
    }
}

/// Swipe kinematics mode for `scroll_until_visible`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrollMovement {
    /// Deterministic momentum-free placement swipe (`SwipeMotion::Place`).
    #[default]
    Exact,
    /// Ballistic flick swipe (`SwipeMotion::Flick`).
    Flick,
}

impl ScrollMovement {
    pub const fn swipe_motion(self) -> SwipeMotion {
        match self {
            Self::Exact => SwipeMotion::Place,
            Self::Flick => SwipeMotion::Flick,
        }
    }
}

fn default_max_swipes() -> u32 {
    DEFAULT_SCROLL_MAX_SWIPES
}

fn default_step_ratio() -> f64 {
    DEFAULT_SCROLL_STEP_RATIO
}

fn default_true() -> bool {
    true
}

fn default_spinner_grace_ms() -> u64 {
    DEFAULT_SCROLL_SPINNER_GRACE_MS
}

fn default_min_visible_ratio() -> f64 {
    DEFAULT_SCROLL_MIN_VISIBLE_RATIO
}

/// Parameters controlling a bounded `scroll_until_visible` loop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScrollUntilVisibleOptions {
    #[serde(
        default,
        alias = "target_text",
        alias = "text",
        skip_serializing_if = "Option::is_none"
    )]
    pub target_text: Option<String>,
    #[serde(
        default,
        alias = "target_role",
        alias = "role",
        skip_serializing_if = "Option::is_none"
    )]
    pub target_role: Option<String>,
    #[serde(
        default,
        alias = "target_ref_id",
        alias = "refId",
        alias = "ref_id",
        skip_serializing_if = "Option::is_none"
    )]
    pub target_ref_id: Option<String>,
    #[serde(default)]
    pub direction: ScrollDirection,
    #[serde(default = "default_max_swipes", alias = "max_swipes")]
    pub max_swipes: u32,
    #[serde(default = "default_step_ratio", alias = "step_ratio")]
    pub step_ratio: f64,
    #[serde(default)]
    pub movement: ScrollMovement,
    #[serde(default = "default_true", alias = "center_target")]
    pub center_target: bool,
    #[serde(default = "default_spinner_grace_ms", alias = "spinner_grace_ms")]
    pub spinner_grace_ms: u64,
    #[serde(default = "default_min_visible_ratio", alias = "min_visible_ratio")]
    pub min_visible_ratio: f64,
    #[serde(
        default,
        alias = "expected_foreground_bundle",
        skip_serializing_if = "Option::is_none"
    )]
    pub expected_foreground_bundle: Option<String>,
}

impl Default for ScrollUntilVisibleOptions {
    fn default() -> Self {
        Self {
            target_text: None,
            target_role: None,
            target_ref_id: None,
            direction: ScrollDirection::Down,
            max_swipes: DEFAULT_SCROLL_MAX_SWIPES,
            step_ratio: DEFAULT_SCROLL_STEP_RATIO,
            movement: ScrollMovement::Exact,
            center_target: true,
            spinner_grace_ms: DEFAULT_SCROLL_SPINNER_GRACE_MS,
            min_visible_ratio: DEFAULT_SCROLL_MIN_VISIBLE_RATIO,
            expected_foreground_bundle: None,
        }
    }
}

impl ScrollUntilVisibleOptions {
    /// Validates target criteria and numeric bounds before dispatching.
    pub fn validate(&self) -> Result<(), PhoneError> {
        let has_text = self
            .target_text
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        let has_ref = self
            .target_ref_id
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        if !has_text && !has_ref {
            return Err(PhoneError::InvalidArgument(
                "scroll_until_visible requires at least one of targetText or targetRefId"
                    .to_owned(),
            ));
        }
        if self.max_swipes == 0 || self.max_swipes > MAX_SCROLL_SWIPES {
            return Err(PhoneError::InvalidArgument(format!(
                "maxSwipes must be in 1..={MAX_SCROLL_SWIPES}"
            )));
        }
        if !self.step_ratio.is_finite() || self.step_ratio <= 0.0 || self.step_ratio > 1.0 {
            return Err(PhoneError::InvalidArgument(
                "stepRatio must be finite and in (0.0, 1.0]".to_owned(),
            ));
        }
        if !self.min_visible_ratio.is_finite()
            || self.min_visible_ratio <= 0.0
            || self.min_visible_ratio > 1.0
        {
            return Err(PhoneError::InvalidArgument(
                "minVisibleRatio must be finite and in (0.0, 1.0]".to_owned(),
            ));
        }
        Ok(())
    }
}

/// Lightweight foreground/lock probe result returned by `probe_foreground` without walking the
/// accessibility tree, capturing screenshots, or mutating the snapshot ring.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForegroundProbe {
    #[serde(default, alias = "foreground_bundle")]
    pub foreground_bundle: Option<String>,
    #[serde(default)]
    pub locked: Option<bool>,
    #[serde(default, alias = "secure_screen_detected")]
    pub secure_screen_detected: bool,
    #[serde(default, alias = "privacy_curtain_active")]
    pub privacy_curtain_active: bool,
    #[serde(
        default,
        alias = "hid_backend",
        skip_serializing_if = "Option::is_none"
    )]
    pub hid_backend: Option<String>,
    /// True when the sidecar attested multi-window / Recents / SystemUI / overlay state in this
    /// probe so host leak guards can evaluate it without falling back to a full background observe.
    #[serde(default, alias = "surface_attested")]
    pub surface_attested: bool,
    #[serde(
        default,
        alias = "visible_windows",
        skip_serializing_if = "Option::is_none"
    )]
    pub visible_windows: Option<Vec<serde_json::Value>>,
    #[serde(
        default,
        alias = "recents_active",
        skip_serializing_if = "Option::is_none"
    )]
    pub recents_active: Option<bool>,
    #[serde(
        default,
        alias = "notification_shade_open",
        skip_serializing_if = "Option::is_none"
    )]
    pub notification_shade_open: Option<bool>,
    #[serde(
        default,
        alias = "secure_overlay_detected",
        skip_serializing_if = "Option::is_none"
    )]
    pub secure_overlay_detected: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notifications: Option<Vec<serde_json::Value>>,
}

impl ForegroundProbe {
    /// Returns `true` when this probe carries explicit multi-surface / Recents / notification-shade
    /// / overlay attestation sufficient for [`crate::detect_sensitive_surface_leak`].
    pub fn has_attested_surface_metadata(&self) -> bool {
        self.surface_attested
            || (self.visible_windows.is_some()
                && self.recents_active.is_some()
                && self.notification_shade_open.is_some()
                && self.secure_overlay_detected.is_some())
    }
}

/// Summary of an active software keyboard whose individual alphanumeric key nodes were
/// compacted out of the wire `elements` list to prevent payload truncation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyboardSummary {
    pub visible: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<BoundingBox>,
    #[serde(default, alias = "omitted_key_count")]
    pub omitted_key_count: usize,
    #[serde(default, alias = "action_keys")]
    pub action_keys: Vec<String>,
}

impl KeyboardSummary {
    /// Returns the keyboard bounding box when finite and positive in both dimensions.
    pub fn positive_bounds(&self) -> Option<BoundingBox> {
        self.bounds.filter(|b| {
            [b.x, b.y, b.width, b.height].iter().all(|v| v.is_finite())
                && b.width > 0.0
                && b.height > 0.0
        })
    }

    /// Returns `true` when the summary reports `visible: true` without any positive on-screen
    /// bounds, omitted keys, or action keys (for example a hardware-keyboard ghost window on iOS).
    pub fn is_ghost(&self) -> bool {
        self.visible
            && self.positive_bounds().is_none()
            && self.omitted_key_count == 0
            && self.action_keys.is_empty()
    }

    /// Returns `true` when the summary attests actual on-screen keyboard presence.
    pub fn has_on_screen_presence(&self) -> bool {
        self.visible && !self.is_ghost()
    }
}
