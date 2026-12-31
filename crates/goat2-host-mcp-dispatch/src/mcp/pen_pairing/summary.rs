//! What the approval card of a `pen.*` write says: the action, the exact identity and how to undo it.

use super::policy::{ResolvedPairingAction as Action, safe_display};

/// Completes "The agent wants to ...".
pub(super) fn card_text(resolved: &Action) -> String {
    let show = |text: &str| safe_display(text);
    let noise = |key: &Option<String>| match key {
        Some(key) => format!(", noise key fingerprint {key}"),
        None => String::new(),
    };
    match resolved {
        Action::PairEnable {
            device_id,
            pen_node_id,
            machine_name,
            fingerprint,
            noise_fingerprint,
            ..
        } => format!(
            "turn on the Pen link to '{}' ({}), Pen node {pen_node_id}, fingerprint {fingerprint}{}. It can be detached again at any time.",
            show(machine_name),
            show(device_id),
            noise(noise_fingerprint),
        ),
        Action::PairRetrust {
            device_id,
            pen_node_id,
            former_pen_node_id,
            machine_name,
            fingerprint,
            former_fingerprint,
            ..
        } => format!(
            "trust a changed identity for '{}' ({}). Before: Pen node {former_pen_node_id}, fingerprint {former_fingerprint}. Now: Pen node {pen_node_id}, fingerprint {fingerprint}. Approve only if you know why this machine's identity changed.",
            show(machine_name),
            show(device_id),
        ),
        Action::PairInvite {
            machine_label,
            local_machine_name,
            fingerprint,
            ..
        } => format!(
            "create a single-use invite that lets a new machine '{}' join this fleet through '{}', fingerprint {fingerprint}. It ends after 10 minutes, and the agent sees it.",
            show(machine_label),
            show(local_machine_name),
        ),
        Action::UnpairDisable {
            device_id,
            pen_node_id,
            machine_name,
            fingerprint,
            noise_fingerprint,
            ..
        } => format!(
            "turn off the Pen link to '{}' ({}), Pen node {pen_node_id}, fingerprint {fingerprint}{}. The binding stays, so it can be attached again.",
            show(machine_name),
            show(device_id),
            noise(noise_fingerprint),
        ),
        Action::UnpairForget {
            device_id,
            pen_node_id,
            machine_name,
            fingerprint,
            noise_fingerprint,
            ..
        } => format!(
            "forget '{}' ({}), Pen node {pen_node_id}, fingerprint {fingerprint}{}. This drops its binding, link and cached cards. It needs a new invite to come back.",
            show(machine_name),
            show(device_id),
            noise(noise_fingerprint),
        ),
        Action::PhoneInviteCreate {
            local_machine_name,
            fingerprint,
            ..
        } => format!(
            "create a single-use phone pairing invite on '{}', fingerprint {fingerprint}. It ends after 2 minutes, and the agent sees it.",
            show(local_machine_name),
        ),
        Action::PhonePairingAnswer {
            pairing_id,
            phone_name,
            platform,
            sas_code,
            accept,
            ..
        } => format!(
            "{} the phone '{}' ({}), pairing {pairing_id}. {}",
            if *accept { "pair" } else { "decline" },
            show(phone_name),
            show(platform),
            if *accept {
                format!("Approve only if the phone shows the code {sas_code}.")
            } else {
                "The phone can try again with a new invite.".to_owned()
            },
        ),
        Action::PhoneInviteCancel {
            invite_id,
            local_machine_name,
            ..
        } => format!(
            "cancel the phone pairing invite {invite_id} on '{}'.",
            show(local_machine_name),
        ),
    }
}
