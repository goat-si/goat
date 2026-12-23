//! `phone.observe` options, and the rule for accepting an `unchanged` answer.
//!
//! An `unchanged` answer carries no elements. It is never treated as an observation: it leaves the
//! snapshot cache, taint and refs as they are, and it is accepted only when it proves on its own that
//! the screen is safe and is the one the caller already holds.

use super::*;
use crate::guards::{detail_has_attested_surface_metadata, detect_sensitive_surface_leak};
use crate::sidecar::ObserveOptions;

/// The sidecar answered `unchanged` in place of a new tree.
pub(super) fn claims_unchanged(receipt: &CommandReceipt) -> bool {
    receipt.verdict == CommandVerdict::Confirmed
        && receipt.detail.get("unchanged") == Some(&Value::Bool(true))
        && !receipt.detail.get("elements").is_some_and(Value::is_array)
}

/// The sidecar's refusal to clear a taint because it judges the observation locked or unknown.
pub const TAINT_CLEAR_REFUSED_CODE: &str = "taint_clear_requires_clean_observation";

fn proves_a_clear_screen(detail: &Value) -> bool {
    let clear = |key: &str| detail.get(key) == Some(&Value::Bool(false));
    clear("locked")
        && clear("secureScreenDetected")
        && clear("privacyCurtainActive")
        && matches!(
            detail.get("hasPasswordField"),
            None | Some(Value::Null | Value::Bool(false))
        )
        && match detail.get("maskedRegions") {
            None | Some(Value::Null) => true,
            Some(Value::Array(regions)) => regions.is_empty(),
            Some(_) => false,
        }
        && detail_has_attested_surface_metadata(detail)
}

impl Goat2PhoneAdapter {
    /// Captures a fresh observation, optionally with a screenshot, subject to fail-closed privacy
    /// checks.
    pub async fn observe_with_image(
        &self,
        target: impl Into<CommandTarget>,
        include_image: bool,
    ) -> CommandReceipt {
        let options = ObserveOptions {
            include_image,
            ..ObserveOptions::default()
        };
        self.observe_with_options(target, &options).await
    }

    /// [Self::observe_with_image] with every option. A receipt whose detail says `unchanged: true`
    /// names the snapshot the caller already holds and carries no snapshot ID of its own.
    pub async fn observe_with_options(
        &self,
        target: impl Into<CommandTarget>,
        options: &ObserveOptions,
    ) -> CommandReceipt {
        let target = target.into();
        let mut options = options.clone();
        if let Some(base) = options.if_changed_since.take()
            && self.may_compare_with(&target.device_id, &base).await
        {
            options.if_changed_since = Some(base.clone());
            let receipt = self.observe_frame(target.clone(), &options).await;
            if !claims_unchanged(&receipt) {
                return without_unchanged(receipt);
            }
            if self.is_the_held_screen(&target.device_id, &base, &receipt) {
                return unchanged_receipt(receipt, &base);
            }
            options.if_changed_since = None;
        }
        without_unchanged(self.observe_frame(target, &options).await)
    }

    /// Whether the host's own taint of `device_id` ends although the sidecar refused to clear.
    ///
    /// A sidecar can judge the caller's clean observation as "locked or unknown" every time, which
    /// kept a session tainted forever after one lost answer. A second, read-only look must then
    /// prove the screen clear. A taint the sidecar holds itself stays, and it still refuses input.
    pub(super) async fn host_taint_may_end(&self, device_id: &str, refused: &PhoneError) -> bool {
        if !refused.to_string().contains(TAINT_CLEAR_REFUSED_CODE)
            || self.privacy_curtain.is_active(device_id)
        {
            return false;
        }
        let target = CommandTarget::new(device_id);
        let Ok(receipt) = self.sidecar.observe_background(&target).await else {
            return false;
        };
        receipt.verdict == CommandVerdict::Confirmed
            && proves_a_clear_screen(&receipt.detail)
            && detect_sensitive_surface_leak(&self.sensitive_denylist, &receipt.detail).is_none()
            && !self.privacy_curtain.is_active(device_id)
    }

    async fn may_compare_with(&self, device_id: &str, base: &str) -> bool {
        self.use_sidecar_for(device_id).await
            && !self.privacy_curtain.is_active(device_id)
            && !self.is_tainted(device_id).await.unwrap_or(true)
            && self
                .cached_snapshot_id(device_id)
                .is_some_and(|held| held.as_str() == base)
    }

    fn is_the_held_screen(&self, device_id: &str, base: &str, receipt: &CommandReceipt) -> bool {
        let detail = &receipt.detail;
        if !proves_a_clear_screen(detail)
            || detect_sensitive_surface_leak(&self.sensitive_denylist, detail).is_some()
        {
            return false;
        }
        let Some(fg) = parse_cached_observation(receipt).foreground_bundle else {
            return false;
        };
        let cache = self.last_observed.lock().unwrap_or_else(|e| e.into_inner());
        let same = cache.get(device_id).is_some_and(|held| {
            held.snapshot_id
                .as_ref()
                .is_some_and(|id| id.as_str() == base)
                && held.secure_boxes_complete
                && held.secure_boxes.is_empty()
                && held
                    .foreground_bundle
                    .as_deref()
                    .is_some_and(|app| app.eq_ignore_ascii_case(&fg))
        });
        drop(cache);
        same && !self.is_protected_app(&fg)
    }
}

fn without_unchanged(mut receipt: CommandReceipt) -> CommandReceipt {
    if let Some(detail) = receipt.detail.as_object_mut() {
        detail.remove("unchanged");
    }
    receipt
}

fn unchanged_receipt(mut receipt: CommandReceipt, base: &str) -> CommandReceipt {
    receipt.snapshot_id = None;
    if let Some(detail) = receipt.detail.as_object_mut() {
        detail.insert("snapshotId".to_owned(), json!(base));
        detail.remove("screenshotBase64");
    }
    receipt
}
