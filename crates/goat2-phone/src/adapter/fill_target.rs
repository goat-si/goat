//! What the host knows about a `phone.type` target before anything is sent.

use super::*;
use crate::cover::{FieldIdentity, KeyboardView, RefoundField};

const SAFARI: &str = "com.apple.mobilesafari";

/// How to type into a target.
#[derive(Debug, Clone, PartialEq)]
pub enum FillPlan {
    /// Hand it to the driver.
    Direct,
    /// The target takes no text.
    NotEditable,
    /// Tap the target first and find `field` again. The iOS Simulator driver pastes text that has no
    /// key, and may hold the place where the field was before the keyboard moved it: there is a
    /// language key by then, and holding it opens its menu.
    FocusFirst { field: FieldIdentity },
}

impl Goat2PhoneAdapter {
    /// Plans typing `text` into `ref_id` of the observation `expected`. Without that observation, or
    /// on a tainted or curtained device, the driver and the usual checks decide.
    pub fn plan_fill(
        &self,
        device_id: &str,
        ref_id: &str,
        expected: Option<&SnapshotId>,
        text: &str,
    ) -> FillPlan {
        if self.is_adapter_tainted(device_id) || self.privacy_curtain.is_active(device_id) {
            return FillPlan::Direct;
        }
        let observed = {
            let cache = self.last_observed.lock().unwrap_or_else(|e| e.into_inner());
            match cache.get(device_id) {
                Some(seen) if expected.is_some() && seen.snapshot_id.as_ref() == expected => {
                    seen.clone()
                }
                _ => return FillPlan::Direct,
            }
        };
        let simulator = observed.platform == Some(Platform::IosSimulator);
        if (!simulator && observed.platform != Some(Platform::PhysicalIos))
            || observed.locked == Some(true)
            || observed.secure_screen_detected
        {
            return FillPlan::Direct;
        }
        let Some(elements) = observed.cover_elements.as_deref() else {
            return FillPlan::Direct;
        };
        let in_safari = observed
            .foreground_bundle
            .as_deref()
            .is_some_and(|app| app.eq_ignore_ascii_case(SAFARI));
        if crate::cover::takes_no_text(elements, ref_id, in_safari, observed.keyboard_visible) {
            return FillPlan::NotEditable;
        }
        if simulator
            && !text.is_ascii()
            && !observed.keyboard_visible
            // After an input the driver knows best whether the ref still stands.
            && !observed.mutated_since_observe
            && let Some(field) = crate::cover::unfocused_field(
                elements,
                ref_id,
                observed.foreground_bundle.as_deref(),
            )
        {
            return FillPlan::FocusFirst { field };
        }
        FillPlan::Direct
    }

    /// Finds a field again in the observation `snapshot`, taken after the field was tapped.
    pub fn refind_field(
        &self,
        device_id: &str,
        snapshot: Option<&SnapshotId>,
        field: &FieldIdentity,
    ) -> RefoundField {
        let cache = self.last_observed.lock().unwrap_or_else(|e| e.into_inner());
        let Some(seen) = cache
            .get(device_id)
            .filter(|seen| snapshot.is_some() && seen.snapshot_id.as_ref() == snapshot)
        else {
            return RefoundField::Missing;
        };
        let same_app = match (&field.app, &seen.foreground_bundle) {
            (Some(before), Some(now)) => before.eq_ignore_ascii_case(now),
            _ => false,
        };
        if !same_app {
            return RefoundField::OtherApp;
        }
        let keyboard = KeyboardView {
            visible: seen.keyboard_visible,
            complete: seen.keyboard_keys_complete,
        };
        seen.cover_elements
            .as_deref()
            .map_or(RefoundField::Missing, |elements| {
                crate::cover::refind_field(elements, keyboard, field)
            })
    }
}
