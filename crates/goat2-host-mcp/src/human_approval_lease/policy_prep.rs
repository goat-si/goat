//! Non-advertised `human_approval/1` R2 policy preparation for protected settings proposals.
//!
//! Per `docs/DECISIONS.md` (2026-12-29), turning `computerUseEnabled` on or changing
//! `HostSettings.remoteLiveAccess` on an agent's proposal requires a `human_approval/1` R2 approval
//! signed on an unlocked paired device via explicit in-app confirmation (`UvMethod::InAppConfirmation`;
//! biometric hardware binding `biometry_current_set` is permanently retired). Until end-to-end
//! approval card delivery and device signing are wired, `human_approval/1` is NOT advertised and
//! the 2026-12-09 `setting_person_only_enable` refusal remains in force.

use goat2_contracts::human_approval::{ApprovalDisplayField, ApprovalRiskClass};
use goat2_host_ports::human_approval::{ActionDescription, ApprovalPolicy};
use serde_json::Value;

/// Canonical MCP action path for settings updates covered by R2 approval prep.
pub const SETTINGS_UPDATE_ACTION: &str = "environment.settings_update";

/// Describes protected settings proposals (`computerUseEnabled: true`, `remoteLiveAccess`) as R2
/// actions bound to the host's current settings revision.
pub struct ProtectedSettingsApprovalPolicy<F> {
    state_revision: F,
}

impl<F: Fn() -> u64 + Send + Sync> ProtectedSettingsApprovalPolicy<F> {
    pub fn new(state_revision: F) -> Self {
        Self { state_revision }
    }
}

impl<F: Fn() -> u64 + Send + Sync> ApprovalPolicy for ProtectedSettingsApprovalPolicy<F> {
    fn describe(&self, action: &str, args: &Value) -> Option<ActionDescription> {
        if action != SETTINGS_UPDATE_ACTION {
            return None;
        }
        let patch = args.get("patch")?.as_object()?;
        // Refuse mixed patches carrying unshown keys so no setting is ever approved unseen.
        if patch
            .keys()
            .any(|k| k != "computerUseEnabled" && k != "remoteLiveAccess")
        {
            return None;
        }
        let enable_cua = patch.get("computerUseEnabled").and_then(Value::as_bool) == Some(true);
        let remote_live = patch.get("remoteLiveAccess").is_some();
        if !enable_cua && !remote_live {
            return None;
        }
        let mut fields = Vec::new();
        let mut subjects = Vec::new();
        if enable_cua {
            subjects.push("computerUseEnabled=true");
            fields.push(ApprovalDisplayField {
                label: "Computer use".into(),
                value: "Enable computer use".into(),
            });
        }
        if let Some(live) = patch.get("remoteLiveAccess") {
            let devices = live
                .get("devices")
                .and_then(Value::as_str)
                .unwrap_or("unchanged");
            let desktop = live
                .get("desktop")
                .and_then(Value::as_str)
                .unwrap_or("unchanged");
            let browser = live
                .get("browser")
                .and_then(Value::as_str)
                .unwrap_or("unchanged");
            subjects.push("remoteLiveAccess");
            fields.push(ApprovalDisplayField {
                label: "Remote live access".into(),
                value: format!("devices={devices}, desktop={desktop}, browser={browser}"),
            });
        }
        Some(ActionDescription {
            risk_class: ApprovalRiskClass::R2,
            subject: subjects.join("+"),
            display_fields: fields,
            sink_digest: None,
            state_revision: (self.state_revision)(),
        })
    }
}
