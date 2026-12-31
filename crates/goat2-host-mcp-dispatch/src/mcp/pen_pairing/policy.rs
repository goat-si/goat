//! Target resolution for guided Pen pairing and VM attach/detach. What the approval card shows comes
//! from live host state, never from caller input.

use goat2_contracts::human_approval::MAX_DISPLAY_VALUE_CHARS;
use goat2_host_ports::mcp::pen_pairing::{format_identity_fingerprint, scrub_pairing_secrets};
use serde::Serialize;
use serde_json::Value;

use crate::api::WsHost;
use crate::core::Host;

/// Host-resolved target and identity metadata for a guided pairing call, with the generation of the state it was
/// read from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) enum ResolvedPairingAction {
    PairEnable {
        device_id: String,
        pen_node_id: String,
        machine_name: String,
        fingerprint: String,
        noise_fingerprint: Option<String>,
        currently_enabled: bool,
        bindings_gen: u64,
    },
    PairRetrust {
        device_id: String,
        pen_node_id: String,
        former_pen_node_id: String,
        machine_name: String,
        fingerprint: String,
        former_fingerprint: String,
        bindings_gen: u64,
    },
    PairInvite {
        machine_label: String,
        local_machine_name: String,
        local_node_id: String,
        fingerprint: String,
        bindings_gen: u64,
    },
    UnpairDisable {
        device_id: String,
        pen_node_id: String,
        machine_name: String,
        fingerprint: String,
        noise_fingerprint: Option<String>,
        currently_enabled: bool,
        bindings_gen: u64,
    },
    UnpairForget {
        device_id: String,
        pen_node_id: String,
        machine_name: String,
        fingerprint: String,
        noise_fingerprint: Option<String>,
        bindings_gen: u64,
    },
    PhoneInviteCreate {
        local_machine_name: String,
        local_node_id: String,
        fingerprint: String,
        paired_count: usize,
        pairing_gen: u64,
    },
    PhonePairingAnswer {
        pairing_id: String,
        invite_id: String,
        phone_name: String,
        platform: String,
        sas_code: String,
        accept: bool,
        pairing_gen: u64,
    },
    PhoneInviteCancel {
        invite_id: String,
        local_machine_name: String,
        local_node_id: String,
        fingerprint: String,
        pairing_gen: u64,
    },
}

/// Failure when resolving the target machine, identity alert, or pending phone pairing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ResolveError {
    PenUnavailable,
    PhonesUnavailable,
    MachineNotFound,
    MachineAmbiguous,
    AlertNotFound,
    PairingNotFound,
    InviteNotLive,
    InvalidAction,
}

impl ResolveError {
    pub(crate) fn code_and_message(&self) -> (&'static str, &'static str) {
        match self {
            Self::PenUnavailable => (
                "pen_unavailable",
                "Remote Pen mesh links or host Pen identity are not available on this host.",
            ),
            Self::PhonesUnavailable => (
                "phones_unavailable",
                "Phone pairing is not available on this host.",
            ),
            Self::MachineNotFound => (
                "machine_not_found",
                "No bound Pen machine matches the requested target.",
            ),
            Self::MachineAmbiguous => (
                "machine_ambiguous",
                "Multiple bound Pen machines share that name; pass the exact deviceId or penNodeId.",
            ),
            Self::AlertNotFound => (
                "identity_alert_not_found",
                "No pending identity alert matches that penNodeId and deviceId.",
            ),
            Self::PairingNotFound => (
                "pairing_not_found",
                "No waiting phone pairing matches that pairingId.",
            ),
            Self::InviteNotLive => (
                "invite_not_live",
                "That phone pairing invite has already ended and is no longer live.",
            ),
            Self::InvalidAction => (
                "invalid_params",
                "Unsupported or malformed pairing request.",
            ),
        }
    }
}

fn local_identity(host: &Host) -> (String, String) {
    match WsHost::this_machine(host) {
        Some(m) => (m.name, m.node_id),
        None => ("this host".to_owned(), "local-host".to_owned()),
    }
}

fn node_fingerprint(pen_node_id: &str) -> String {
    format_identity_fingerprint("pen.node", pen_node_id)
}

fn noise_key_fingerprint(noise_pub: &str) -> String {
    format_identity_fingerprint("pen.noise_pub", noise_pub)
}

struct BoundMachineInfo {
    pen_node_id: String,
    device_id: String,
    machine_name: String,
    fingerprint: String,
    noise_fingerprint: Option<String>,
    currently_enabled: bool,
    bindings_gen: u64,
}

fn resolve_bound_machine(host: &Host, target: &str) -> Result<BoundMachineInfo, ResolveError> {
    let links = host
        .mesh_state()
        .pen_links()
        .ok_or(ResolveError::PenUnavailable)?;
    let query = target.trim();
    let bindings_gen = links.bindings_generation();
    let (pen_node_id, device_id, machine_name) = match links.resolve_host_target_named(query) {
        Ok((pen_node_id, device_id, name)) => {
            let label = if name.trim().is_empty() {
                device_id.clone()
            } else {
                name
            };
            (pen_node_id, device_id, label)
        }
        Err(goat2_host_mesh::pen_links::PeerStatusError::Ambiguous) => {
            return Err(ResolveError::MachineAmbiguous);
        }
        Err(goat2_host_mesh::pen_links::PeerStatusError::NotFound) => {
            // For offline bound machines, read the real persisted Pen node ID from Bindings
            // (never a placeholder string). Refuse fail-closed if no binding exists.
            let pen_node_id = links
                .bound_node_for_device(query)
                .ok_or(ResolveError::MachineNotFound)?;
            (pen_node_id, query.to_owned(), query.to_owned())
        }
        Err(_) => return Err(ResolveError::MachineNotFound),
    };
    let currently_enabled = links.machine_enabled(&device_id).unwrap_or(true);
    let fingerprint = node_fingerprint(&pen_node_id);
    let noise_fingerprint = links
        .member_noise_pub(&pen_node_id)
        .filter(|k| !k.trim().is_empty())
        .map(|k| noise_key_fingerprint(&k));
    Ok(BoundMachineInfo {
        pen_node_id,
        device_id,
        machine_name,
        fingerprint,
        noise_fingerprint,
        currently_enabled,
        bindings_gen,
    })
}

/// Resolve canonical `args` against live host state (`PenLinks`, `IdentityAlerts`, `Phones`).
pub(crate) fn resolve_action(
    host: &Host,
    action: &str,
    args: &Value,
) -> Result<ResolvedPairingAction, ResolveError> {
    match action {
        "pen.pair_machine" => {
            let mode = args.get("mode").and_then(Value::as_str).unwrap_or("");
            match mode {
                "enable" => {
                    let target = args
                        .get("target")
                        .and_then(Value::as_str)
                        .ok_or(ResolveError::InvalidAction)?;
                    let info = resolve_bound_machine(host, target)?;
                    Ok(ResolvedPairingAction::PairEnable {
                        device_id: info.device_id,
                        pen_node_id: info.pen_node_id,
                        machine_name: info.machine_name,
                        fingerprint: info.fingerprint,
                        noise_fingerprint: info.noise_fingerprint,
                        currently_enabled: info.currently_enabled,
                        bindings_gen: info.bindings_gen,
                    })
                }
                "retrust" => {
                    let pen_node_id = args
                        .get("penNodeId")
                        .and_then(Value::as_str)
                        .ok_or(ResolveError::InvalidAction)?
                        .to_owned();
                    let device_id = args
                        .get("deviceId")
                        .and_then(Value::as_str)
                        .ok_or(ResolveError::InvalidAction)?
                        .to_owned();
                    let links = host
                        .mesh_state()
                        .pen_links()
                        .ok_or(ResolveError::PenUnavailable)?;
                    let claimed = host.identity_alerts().claimed(&pen_node_id);
                    let former_pen_node_id = links
                        .bound_node_for_device(&device_id)
                        .ok_or(ResolveError::AlertNotFound)?;
                    if claimed.as_deref() != Some(device_id.as_str())
                        || former_pen_node_id == pen_node_id
                    {
                        return Err(ResolveError::AlertNotFound);
                    }
                    let machine_name = links
                        .name_of_node(&pen_node_id)
                        .or_else(|| links.name_of_node(&former_pen_node_id))
                        .filter(|n| !n.trim().is_empty())
                        .unwrap_or_else(|| device_id.clone());
                    Ok(ResolvedPairingAction::PairRetrust {
                        device_id,
                        fingerprint: node_fingerprint(&pen_node_id),
                        former_fingerprint: node_fingerprint(&former_pen_node_id),
                        pen_node_id,
                        former_pen_node_id,
                        machine_name,
                        bindings_gen: links.bindings_generation(),
                    })
                }
                "invite" => {
                    let machine_label = args
                        .get("machineLabel")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or(ResolveError::InvalidAction)?
                        .to_owned();
                    let (local_machine_name, local_node_id) = local_identity(host);
                    let bindings_gen = host
                        .mesh_state()
                        .pen_links()
                        .map_or(0, |l| l.bindings_generation());
                    Ok(ResolvedPairingAction::PairInvite {
                        machine_label,
                        local_machine_name,
                        fingerprint: node_fingerprint(&local_node_id),
                        local_node_id,
                        bindings_gen,
                    })
                }
                _ => Err(ResolveError::InvalidAction),
            }
        }
        "pen.unpair_machine" => {
            let target = args
                .get("target")
                .and_then(Value::as_str)
                .ok_or(ResolveError::InvalidAction)?;
            let mode = args
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or("disable");
            let info = resolve_bound_machine(host, target)?;
            match mode {
                "disable" => Ok(ResolvedPairingAction::UnpairDisable {
                    device_id: info.device_id,
                    pen_node_id: info.pen_node_id,
                    machine_name: info.machine_name,
                    fingerprint: info.fingerprint,
                    noise_fingerprint: info.noise_fingerprint,
                    currently_enabled: info.currently_enabled,
                    bindings_gen: info.bindings_gen,
                }),
                "forget" => Ok(ResolvedPairingAction::UnpairForget {
                    device_id: info.device_id,
                    pen_node_id: info.pen_node_id,
                    machine_name: info.machine_name,
                    fingerprint: info.fingerprint,
                    noise_fingerprint: info.noise_fingerprint,
                    bindings_gen: info.bindings_gen,
                }),
                _ => Err(ResolveError::InvalidAction),
            }
        }
        "pen.create_phone_invite" => {
            let phones = host
                .mesh_state()
                .phones()
                .get()
                .ok_or(ResolveError::PhonesUnavailable)?;
            let (local_machine_name, local_node_id) = local_identity(host);
            Ok(ResolvedPairingAction::PhoneInviteCreate {
                local_machine_name,
                fingerprint: node_fingerprint(&local_node_id),
                local_node_id,
                paired_count: phones.rows().len(),
                pairing_gen: phones.current_pairing_gen(),
            })
        }
        "pen.answer_phone_pairing" => {
            let phones = host
                .mesh_state()
                .phones()
                .get()
                .ok_or(ResolveError::PhonesUnavailable)?;
            let pairing_id = args
                .get("pairingId")
                .and_then(Value::as_str)
                .ok_or(ResolveError::InvalidAction)?;
            let accept = args
                .get("accept")
                .and_then(Value::as_bool)
                .ok_or(ResolveError::InvalidAction)?;
            let view = phones
                .waiting()
                .into_iter()
                .find(|v| v.pairing_id == pairing_id)
                .ok_or(ResolveError::PairingNotFound)?;
            Ok(ResolvedPairingAction::PhonePairingAnswer {
                pairing_id: view.pairing_id,
                invite_id: view.invite_id,
                phone_name: view.name,
                platform: view.platform,
                sas_code: view.code,
                accept,
                pairing_gen: phones.current_pairing_gen(),
            })
        }
        "pen.cancel_phone_invite" => {
            let phones = host
                .mesh_state()
                .phones()
                .get()
                .ok_or(ResolveError::PhonesUnavailable)?;
            let invite_id = args
                .get("inviteId")
                .and_then(Value::as_str)
                .ok_or(ResolveError::InvalidAction)?
                .to_owned();
            if phones
                .recent_invite_ends()
                .iter()
                .any(|end| end.invite_id == invite_id)
            {
                return Err(ResolveError::InviteNotLive);
            }
            let (local_machine_name, local_node_id) = local_identity(host);
            Ok(ResolvedPairingAction::PhoneInviteCancel {
                fingerprint: node_fingerprint(&local_node_id),
                invite_id,
                local_machine_name,
                local_node_id,
                pairing_gen: phones.current_pairing_gen(),
            })
        }
        _ => Err(ResolveError::InvalidAction),
    }
}

pub(super) fn safe_display(raw: &str) -> String {
    let scrubbed = scrub_pairing_secrets(raw);
    let cleaned: String = scrubbed
        .chars()
        .map(|c| {
            if c.is_control()
                || (c.is_whitespace() && c != ' ')
                || matches!(
                    c,
                    '\u{00AD}'
                        | '\u{034F}'
                        | '\u{061C}'
                        | '\u{115F}'
                        | '\u{1160}'
                        | '\u{17B4}'
                        | '\u{17B5}'
                        | '\u{180B}'..='\u{180F}'
                        | '\u{200B}'..='\u{200F}'
                        | '\u{2028}'..='\u{202E}'
                        | '\u{2060}'..='\u{206F}'
                        | '\u{2800}'
                        | '\u{3164}'
                        | '\u{FE00}'..='\u{FE0F}'
                        | '\u{FEFF}'
                        | '\u{FFA0}'
                        | '\u{FFF0}'..='\u{FFFB}'
                        | '\u{1BCA0}'..='\u{1BCA3}'
                        | '\u{1D173}'..='\u{1D17A}'
                        | '\u{E0000}'..='\u{E0FFF}'
                )
            {
                ' '
            } else {
                c
            }
        })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = if collapsed.is_empty() {
        "unknown".to_owned()
    } else {
        collapsed
    };
    trimmed.chars().take(MAX_DISPLAY_VALUE_CHARS).collect()
}
