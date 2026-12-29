//! Structured non-secret target summary JSON for `NeedsHuman.next.args` R4 confirmation popups.

use serde_json::{Value, json};

use super::policy::{ResolvedPairingAction, safe_display};

/// Build the human-readable title and structured non-secret target summary for `NeedsHuman`.
pub(crate) fn target_summary_json(resolved: &ResolvedPairingAction) -> (String, Value) {
    match resolved {
        ResolvedPairingAction::PairEnable {
            device_id,
            pen_node_id,
            machine_name,
            fingerprint,
            noise_fingerprint,
            ..
        } => (
            format!(
                "Confirm R4 VM reattach for '{}' ({}) [fingerprint {}] with 1 click in GOAT.",
                safe_display(machine_name),
                safe_display(device_id),
                fingerprint
            ),
            json!({
                "action": "enable",
                "targetLabel": safe_display(machine_name),
                "deviceId": device_id,
                "penNodeId": pen_node_id,
                "fingerprint": fingerprint,
                "noiseFingerprint": noise_fingerprint,
                "reversible": true,
                "reversibilityNote": "Reversible via pen.unpair_machine (mode='disable').",
            }),
        ),
        ResolvedPairingAction::PairRetrust {
            device_id,
            pen_node_id,
            former_pen_node_id,
            machine_name,
            fingerprint,
            former_fingerprint,
            ..
        } => (
            format!(
                "Confirm R4 identity re-trust for '{}' ({}) replacing {} with {} [fingerprint {}] with 1 click in GOAT.",
                safe_display(machine_name),
                safe_display(device_id),
                former_pen_node_id,
                pen_node_id,
                fingerprint
            ),
            json!({
                "action": "retrust",
                "targetLabel": safe_display(machine_name),
                "deviceId": device_id,
                "penNodeId": pen_node_id,
                "formerPenNodeId": former_pen_node_id,
                "fingerprint": fingerprint,
                "formerFingerprint": former_fingerprint,
                "reversible": true,
                "reversibilityNote": "Replaces binding; can be detached with pen.unpair_machine (mode='forget').",
            }),
        ),
        ResolvedPairingAction::PairInvite {
            machine_label,
            local_machine_name,
            local_node_id,
            fingerprint,
            ..
        } => (
            format!(
                "Confirm R4 Pen machine invite for '{}' on hub '{}' [fingerprint {}] with 1 click in GOAT.",
                safe_display(machine_label),
                safe_display(local_machine_name),
                fingerprint
            ),
            json!({
                "action": "invite",
                "targetLabel": safe_display(machine_label),
                "hubMachine": safe_display(local_machine_name),
                "hubNodeId": local_node_id,
                "fingerprint": fingerprint,
                "ttlSeconds": 600,
                "reversible": true,
                "reversibilityNote": "Single-use invite expires in 10 minutes; attached VM can be detached anytime.",
            }),
        ),
        ResolvedPairingAction::UnpairDisable {
            device_id,
            pen_node_id,
            machine_name,
            fingerprint,
            noise_fingerprint,
            ..
        } => (
            format!(
                "Confirm R4 reversible VM detach for '{}' ({}) [fingerprint {}] with 1 click in GOAT.",
                safe_display(machine_name),
                safe_display(device_id),
                fingerprint
            ),
            json!({
                "action": "disable",
                "targetLabel": safe_display(machine_name),
                "deviceId": device_id,
                "penNodeId": pen_node_id,
                "fingerprint": fingerprint,
                "noiseFingerprint": noise_fingerprint,
                "reversible": true,
                "reversibilityNote": "Keeps Pen binding; reattach anytime via pen.pair_machine (mode='enable').",
            }),
        ),
        ResolvedPairingAction::UnpairForget {
            device_id,
            pen_node_id,
            machine_name,
            fingerprint,
            noise_fingerprint,
            ..
        } => (
            format!(
                "Confirm R4 hard VM unpair (forget) for '{}' ({}) [fingerprint {}] with 1 click in GOAT.",
                safe_display(machine_name),
                safe_display(device_id),
                fingerprint
            ),
            json!({
                "action": "forget",
                "targetLabel": safe_display(machine_name),
                "deviceId": device_id,
                "penNodeId": pen_node_id,
                "fingerprint": fingerprint,
                "noiseFingerprint": noise_fingerprint,
                "reversible": false,
                "reversibilityNote": "Drops Pen binding and cached cards; VM must re-pair with an invite to rejoin.",
            }),
        ),
        ResolvedPairingAction::PhoneInviteCreate {
            local_machine_name,
            local_node_id,
            fingerprint,
            ..
        } => (
            format!(
                "Confirm R4 2-minute phone pairing invite on '{}' [fingerprint {}] with 1 click in GOAT.",
                safe_display(local_machine_name),
                fingerprint
            ),
            json!({
                "action": "create_phone_invite",
                "targetLabel": safe_display(local_machine_name),
                "hubNodeId": local_node_id,
                "fingerprint": fingerprint,
                "ttlSeconds": 120,
                "reversible": true,
                "reversibilityNote": "Expires in 120 seconds; cancel anytime with pen.cancel_phone_invite.",
            }),
        ),
        ResolvedPairingAction::PhonePairingAnswer {
            pairing_id,
            invite_id,
            phone_name,
            platform,
            sas_code,
            accept,
            ..
        } => (
            format!(
                "Confirm R4 phone pairing ({}) for '{}' ({}) with 6-digit SAS code {} in GOAT.",
                if *accept { "accept" } else { "decline" },
                safe_display(phone_name),
                safe_display(platform),
                sas_code
            ),
            json!({
                "action": if *accept { "accept_phone_pairing" } else { "decline_phone_pairing" },
                "targetLabel": safe_display(phone_name),
                "platform": safe_display(platform),
                "pairingId": pairing_id,
                "inviteId": invite_id,
                "sasCode": sas_code,
                "reversible": true,
                "reversibilityNote": "Paired phones can be revoked anytime in Settings > Machines > Devices.",
            }),
        ),
        ResolvedPairingAction::PhoneInviteCancel {
            invite_id,
            local_machine_name,
            local_node_id,
            fingerprint,
            ..
        } => (
            format!(
                "Confirm R4 phone invite cancellation for {} on '{}' [fingerprint {}] with 1 click in GOAT.",
                invite_id,
                safe_display(local_machine_name),
                fingerprint
            ),
            json!({
                "action": "cancel_phone_invite",
                "targetLabel": safe_display(local_machine_name),
                "hubNodeId": local_node_id,
                "inviteId": invite_id,
                "fingerprint": fingerprint,
                "reversible": true,
                "reversibilityNote": "Ends live invite immediately; create a new invite anytime.",
            }),
        ),
    }
}
