//! Remote live access policy (owner 2026-12-09, opt-out): how far a person on another machine or a
//! paired phone may reach this machine's live surfaces. Each surface is `off`, `view` (watch only) or
//! `control` (watch, take over and send input); every surface defaults to `control`. A person's
//! setting: agents never change it. The owner host enforces it on every remote live view and input
//! path, and advertises [LIVE_ACCESS_CAPABILITY] once it does.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Mesh and phone hello capability: this host enforces [RemoteLiveAccess] on every remote live path.
pub const LIVE_ACCESS_CAPABILITY: &str = "live_access/1";

/// How far remote people may reach one live surface. Ordered: `off` < `view` < `control`.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    TS,
    JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum LiveAccessMode {
    /// No remote picture and no remote input.
    Off,
    /// Remote people watch; taking over and input are refused.
    View,
    /// Remote people watch, take over and send input (the default).
    #[default]
    Control,
}

/// One live surface of this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveAccessSurface {
    /// Phones, simulators and emulators attached to this machine.
    Devices,
    /// This machine's desktop (computer use live view).
    Desktop,
    /// Agent browser tabs on this machine.
    Browser,
}

impl LiveAccessSurface {
    /// Every surface, in a fixed order.
    pub const ALL: [LiveAccessSurface; 3] = [Self::Devices, Self::Desktop, Self::Browser];
}

/// [crate::HostSettings::remote_live_access]: one [LiveAccessMode] per surface.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteLiveAccess {
    #[serde(default)]
    #[ts(as = "Option<LiveAccessMode>", optional)]
    pub devices: LiveAccessMode,
    #[serde(default)]
    #[ts(as = "Option<LiveAccessMode>", optional)]
    pub desktop: LiveAccessMode,
    #[serde(default)]
    #[ts(as = "Option<LiveAccessMode>", optional)]
    pub browser: LiveAccessMode,
}

impl RemoteLiveAccess {
    /// The mode of one surface.
    pub fn mode(&self, surface: LiveAccessSurface) -> LiveAccessMode {
        match surface {
            LiveAccessSurface::Devices => self.devices,
            LiveAccessSurface::Desktop => self.desktop,
            LiveAccessSurface::Browser => self.browser,
        }
    }

    /// This policy with the fields `patch` names replaced.
    pub fn apply(mut self, patch: &RemoteLiveAccessPatch) -> Self {
        if let Some(mode) = patch.devices {
            self.devices = mode;
        }
        if let Some(mode) = patch.desktop {
            self.desktop = mode;
        }
        if let Some(mode) = patch.browser {
            self.browser = mode;
        }
        self
    }

    /// Whether `surface` is lower in `next` than here (control to view, anything to off).
    pub fn lowered(&self, next: &RemoteLiveAccess, surface: LiveAccessSurface) -> bool {
        next.mode(surface) < self.mode(surface)
    }
}

/// `update_settings.remoteLiveAccess`: the surfaces to change; absent ones stay. At least one is
/// required and `null` is refused.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteLiveAccessPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "LiveAccessMode")]
    pub devices: Option<LiveAccessMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "LiveAccessMode")]
    pub desktop: Option<LiveAccessMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "LiveAccessMode")]
    pub browser: Option<LiveAccessMode>,
}

impl<'de> Deserialize<'de> for RemoteLiveAccessPatch {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Raw {
            #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
            devices: Option<LiveAccessMode>,
            #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
            desktop: Option<LiveAccessMode>,
            #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
            browser: Option<LiveAccessMode>,
        }
        let raw = Raw::deserialize(d)?;
        if raw.devices.is_none() && raw.desktop.is_none() && raw.browser.is_none() {
            return Err(serde::de::Error::custom(
                "remoteLiveAccess must name at least one surface",
            ));
        }
        Ok(Self {
            devices: raw.devices,
            desktop: raw.desktop,
            browser: raw.browser,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn defaults_allow_control_everywhere() {
        let access: RemoteLiveAccess = serde_json::from_value(json!({})).unwrap();
        for surface in LiveAccessSurface::ALL {
            assert_eq!(access.mode(surface), LiveAccessMode::Control);
        }
        assert_eq!(access, RemoteLiveAccess::default());
        let partial: RemoteLiveAccess = serde_json::from_value(json!({"desktop": "view"})).unwrap();
        assert_eq!(partial.desktop, LiveAccessMode::View);
        assert_eq!(partial.devices, LiveAccessMode::Control);
    }

    #[test]
    fn modes_are_ordered_and_lowering_is_detected_per_surface() {
        assert!(LiveAccessMode::Off < LiveAccessMode::View);
        assert!(LiveAccessMode::View < LiveAccessMode::Control);
        let prev = RemoteLiveAccess::default();
        let next = prev.apply(&RemoteLiveAccessPatch {
            browser: Some(LiveAccessMode::View),
            ..Default::default()
        });
        assert!(prev.lowered(&next, LiveAccessSurface::Browser));
        assert!(!prev.lowered(&next, LiveAccessSurface::Desktop));
        assert!(!next.lowered(&prev, LiveAccessSurface::Browser));
    }

    #[test]
    fn patch_refuses_empty_null_unknown_and_bad_modes() {
        for bad in [
            json!({}),
            json!({"devices": null}),
            json!({"devices": "view", "phones": "off"}),
            json!({"desktop": "watch"}),
            json!(null),
        ] {
            assert!(
                serde_json::from_value::<RemoteLiveAccessPatch>(bad.clone()).is_err(),
                "{bad}"
            );
        }
        let ok: RemoteLiveAccessPatch = serde_json::from_value(json!({"devices": "off"})).unwrap();
        assert_eq!(ok.devices, Some(LiveAccessMode::Off));
        assert_eq!(serde_json::to_value(ok).unwrap(), json!({"devices": "off"}));
    }
}
