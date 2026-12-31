//! Execution of the `pen.*` guided pairing MCP tools behind the control-plane write gate.

use crate::mcp::refusal;
use goat2_host_ports::mcp::pen_pairing::{
    PenAnswerPhonePairingArgs, PenCancelPhoneInviteArgs, PenCreatePhoneInviteArgs,
    PenPairMachineArgs, PenPhonePairingsArgs, PenUnpairMachineArgs,
    canonical_answer_phone_pairing_args, canonical_cancel_phone_invite_args,
    canonical_create_phone_invite_args, canonical_pair_machine_args, canonical_unpair_machine_args,
    scrub_pairing_secrets, validate_answer_phone_pairing, validate_cancel_phone_invite,
    validate_create_phone_invite, validate_pair_machine, validate_unpair_machine,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::api::{Caller, ErrorCode, SurfaceResult};
use crate::core::Host;

use super::policy::{ResolveError, ResolvedPairingAction, resolve_action, safe_display};
use super::summary::card_text;

fn invalid_params(msg: impl Into<String>) -> SurfaceResult {
    refusal::invalid_params(scrub_pairing_secrets(&msg.into()))
}

// discipline-allow: suppression-reason SurfaceResult is the canonical MCP handler error return type across goat2-host-mcp-dispatch
#[allow(clippy::result_large_err)]
fn check_reader(host: &Host, caller: &Caller) -> Result<(), SurfaceResult> {
    if !host.caller_live(caller) {
        return Err(refusal::precondition(
            "no_active_run",
            "the calling run has ended, so nothing ran",
        ));
    }
    let Some(card) = host.store().card(&caller.thread_id) else {
        return Err(refusal::not_found(
            "thread_not_found",
            "calling thread not found",
        ));
    };
    if card.archived_at.is_some() {
        return Err(refusal::precondition(
            "thread_archived",
            "the calling thread is archived",
        ));
    }
    Ok(())
}

fn resolve_error_to_surface(err: ResolveError) -> SurfaceResult {
    let (reason, message) = err.code_and_message();
    let code = match err {
        ResolveError::PenUnavailable | ResolveError::PhonesUnavailable => ErrorCode::Unavailable,
        ResolveError::MachineNotFound
        | ResolveError::AlertNotFound
        | ResolveError::PairingNotFound
        | ResolveError::InviteNotLive => ErrorCode::NotFound,
        ResolveError::MachineAmbiguous | ResolveError::InvalidAction => ErrorCode::InvalidRequest,
    };
    SurfaceResult::err(
        code,
        reason,
        message,
        matches!(code, ErrorCode::Unavailable),
    )
}

/// Read-only `pen.phone_pairings`: returns paired phone metadata (no private keys) and pending
/// pairing requests including each request's 6-digit SAS verification code.
pub(crate) async fn handle_phone_pairings(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    if let Err(err) = serde_json::from_value::<PenPhonePairingsArgs>(args) {
        return invalid_params(err.to_string());
    }
    if let Err(res) = check_reader(host, caller) {
        return res;
    }
    let Some(phones) = host.mesh_state().phones().get().cloned() else {
        return resolve_error_to_surface(ResolveError::PhonesUnavailable);
    };
    let paired = phones.rows();
    let waiting: Vec<Value> = phones
        .waiting()
        .into_iter()
        .map(|w| {
            json!({
                "pairingId": w.pairing_id,
                "inviteId": w.invite_id,
                "sasCode": w.code,
                "name": w.name,
                "platform": w.platform,
                "expiresAt": w.expires_at,
            })
        })
        .collect();
    SurfaceResult::ok(json!({
        "phones": paired,
        "waitingPairings": waiting,
        "phoneCount": paired.len(),
        "maxPhones": goat2_contracts::MAX_PHONES,
    }))
}

/// The parts of a call that an approval covers or its card shows.
struct PenWrite<'a> {
    path: &'static str,
    args: Value,
    reason: Option<&'a str>,
    client_request_id: &'a str,
}

/// Resolves the target, passes the write gate for exactly that target, state and call, and runs
/// `execute_fn` under the run fence. A target that moved while the gate was checked is refused.
async fn gate_and_execute<F, Fut>(
    host: &Host,
    caller: &Caller,
    call: PenWrite<'_>,
    execute_fn: F,
) -> SurfaceResult
where
    F: FnOnce(ResolvedPairingAction) -> Fut,
    Fut: std::future::Future<Output = Result<Value, SurfaceResult>>,
{
    let action = "Changing paired machines or phones";
    if let Err(err) = crate::bot::capabilities::authorize_local_owner(host, caller, action) {
        return (*err).into();
    }
    let resolved = match resolve_action(host, call.path, &call.args) {
        Ok(resolved) => resolved,
        Err(err) => return resolve_error_to_surface(err),
    };
    let bound = json!([call.path, call.client_request_id, resolved]);
    let mut target = format!(
        "{:x}|{}",
        Sha256::digest(bound.to_string()),
        card_text(&resolved)
    );
    if let Some(reason) = call.reason {
        target.push_str(&format!(" The agent's reason: {:?}", safe_display(reason)));
    }
    let _fenced = match crate::control::gate::fence_and_authorize_write(
        host,
        caller,
        call.path,
        Some(&target),
    )
    .await
    {
        Ok(guard) => guard,
        Err(refused) => return refused,
    };
    match resolve_action(host, call.path, &call.args) {
        Ok(now) if now == resolved => {}
        _ => return state_changed(),
    }
    match execute_fn(resolved).await {
        Ok(value) => SurfaceResult::ok(value),
        Err(err) => err,
    }
}

fn state_changed() -> SurfaceResult {
    refusal::denied(
        "approval_state_changed",
        "The machine or phone changed while this call was checked, so nothing ran. Read its state and call again.",
    )
}

pub(crate) async fn handle_pair_machine(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let decoded: PenPairMachineArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if let Err(msg) = validate_pair_machine(&decoded) {
        return invalid_params(msg);
    }
    let call = PenWrite {
        path: "pen.pair_machine",
        args: canonical_pair_machine_args(&decoded),
        reason: decoded.reason.as_deref(),
        client_request_id: &decoded.client_request_id,
    };
    gate_and_execute(host, caller, call, |resolved| async move {
        match resolved {
            ResolvedPairingAction::PairEnable {
                device_id,
                pen_node_id,
                machine_name,
                fingerprint,
                ..
            } => {
                let links = host
                    .mesh_state()
                    .pen_links()
                    .ok_or_else(|| resolve_error_to_surface(ResolveError::PenUnavailable))?;
                links
                    .set_machine_enabled_for_node(&device_id, &pen_node_id, true)
                    .map_err(|err| {
                        let msg = match err {
                            goat2_host_mesh::pen_links::MachineEnableError::NotFound => {
                                "Machine binding changed or was not found.".to_owned()
                            }
                            goat2_host_mesh::pen_links::MachineEnableError::Persist(io) => {
                                scrub_pairing_secrets(&io.to_string())
                            }
                        };
                        refusal::precondition("machine_enable_failed", msg)
                    })?;
                Ok(json!({
                    "paired": true,
                    "mode": "enable",
                    "deviceId": device_id,
                    "penNodeId": pen_node_id,
                    "machineName": machine_name,
                    "fingerprint": fingerprint,
                    "enabled": true,
                }))
            }
            ResolvedPairingAction::PairRetrust {
                device_id,
                pen_node_id,
                former_pen_node_id,
                machine_name,
                fingerprint,
                ..
            } => {
                let links = host
                    .mesh_state()
                    .pen_links()
                    .ok_or_else(|| resolve_error_to_surface(ResolveError::PenUnavailable))?;
                if links.bound_node_for_device(&device_id).as_deref()
                    != Some(former_pen_node_id.as_str())
                {
                    return Err(state_changed());
                }
                match links.trust(&pen_node_id, &device_id) {
                    goat2_host_mesh::pen_links::Trust::Done => Ok(json!({
                        "paired": true,
                        "mode": "retrust",
                        "trusted": true,
                        "deviceId": device_id,
                        "penNodeId": pen_node_id,
                        "formerPenNodeId": former_pen_node_id,
                        "machineName": machine_name,
                        "fingerprint": fingerprint,
                    })),
                    goat2_host_mesh::pen_links::Trust::NoAlert => {
                        Err(resolve_error_to_surface(ResolveError::AlertNotFound))
                    }
                    goat2_host_mesh::pen_links::Trust::Changed => Err(refusal::precondition(
                        "identity_changed",
                        "The machine identity changed after the approval. Call again.",
                    )),
                }
            }
            ResolvedPairingAction::PairInvite {
                machine_label,
                local_machine_name,
                local_node_id,
                fingerprint,
                ..
            } => {
                let invite =
                    goat2_host_mesh::machine_invite::create_invite(&host.options().data_dir)
                        .await
                        .map_err(|err| {
                            let (code, reason, retryable) = match &err {
                            goat2_host_mesh::machine_invite::MachineInviteError::Unavailable(_) => {
                                (ErrorCode::Unavailable, "pen_invite_unavailable", true)
                            }
                            goat2_host_mesh::machine_invite::MachineInviteError::Refused(_) => {
                                (ErrorCode::FailedPrecondition, "pen_invite_refused", false)
                            }
                        };
                            SurfaceResult::err(
                                code,
                                reason,
                                scrub_pairing_secrets(err.message()),
                                retryable,
                            )
                        })?;
                Ok(json!({
                    "inviteCreated": true,
                    "mode": "invite",
                    "machineLabel": machine_label,
                    "hubMachine": local_machine_name,
                    "hubNodeId": local_node_id,
                    "fingerprint": fingerprint,
                    "expiresAt": invite.expires_at,
                    "invite": invite,
                    "ttlSeconds": goat2_host_mesh::machine_invite::INVITE_TTL.as_secs(),
                }))
            }
            _ => Err(resolve_error_to_surface(ResolveError::InvalidAction)),
        }
    })
    .await
}

pub(crate) async fn handle_unpair_machine(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let decoded: PenUnpairMachineArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if let Err(msg) = validate_unpair_machine(&decoded) {
        return invalid_params(msg);
    }
    let call = PenWrite {
        path: "pen.unpair_machine",
        args: canonical_unpair_machine_args(&decoded),
        reason: decoded.reason.as_deref(),
        client_request_id: &decoded.client_request_id,
    };
    gate_and_execute(host, caller, call, |resolved| async move {
        let links = host
            .mesh_state()
            .pen_links()
            .ok_or_else(|| resolve_error_to_surface(ResolveError::PenUnavailable))?;
        match resolved {
            ResolvedPairingAction::UnpairDisable {
                device_id,
                pen_node_id,
                machine_name,
                fingerprint,
                ..
            } => {
                links
                    .set_machine_enabled_for_node(&device_id, &pen_node_id, false)
                    .map_err(|err| {
                        let msg = match err {
                            goat2_host_mesh::pen_links::MachineEnableError::NotFound => {
                                "Machine binding changed or was not found.".to_owned()
                            }
                            goat2_host_mesh::pen_links::MachineEnableError::Persist(io) => {
                                scrub_pairing_secrets(&io.to_string())
                            }
                        };
                        refusal::precondition("machine_disable_failed", msg)
                    })?;
                Ok(json!({
                    "detached": true,
                    "mode": "disable",
                    "reversible": true,
                    "deviceId": device_id,
                    "penNodeId": pen_node_id,
                    "machineName": machine_name,
                    "fingerprint": fingerprint,
                    "enabled": false,
                }))
            }
            ResolvedPairingAction::UnpairForget {
                device_id,
                pen_node_id,
                machine_name,
                fingerprint,
                ..
            } => {
                if !links.forget_for_node(&device_id, &pen_node_id) {
                    return Err(resolve_error_to_surface(ResolveError::MachineNotFound));
                }
                Ok(json!({
                    "detached": true,
                    "forgotten": true,
                    "mode": "forget",
                    "reversible": false,
                    "deviceId": device_id,
                    "penNodeId": pen_node_id,
                    "machineName": machine_name,
                    "fingerprint": fingerprint,
                }))
            }
            _ => Err(resolve_error_to_surface(ResolveError::InvalidAction)),
        }
    })
    .await
}

pub(crate) async fn handle_create_phone_invite(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let decoded: PenCreatePhoneInviteArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if let Err(msg) = validate_create_phone_invite(&decoded) {
        return invalid_params(msg);
    }
    let call = PenWrite {
        path: "pen.create_phone_invite",
        args: canonical_create_phone_invite_args(),
        reason: decoded.reason.as_deref(),
        client_request_id: &decoded.client_request_id,
    };
    gate_and_execute(host, caller, call, |resolved| async move {
        let ResolvedPairingAction::PhoneInviteCreate {
            local_machine_name,
            local_node_id,
            fingerprint,
            ..
        } = resolved
        else {
            return Err(resolve_error_to_surface(ResolveError::InvalidAction));
        };
        let phones = host
            .mesh_state()
            .phones()
            .get()
            .cloned()
            .ok_or_else(|| resolve_error_to_surface(ResolveError::PhonesUnavailable))?;
        let invite = phones.create_invite().await.map_err(|err| {
            refusal::precondition(
                "phone_invite_failed",
                scrub_pairing_secrets(&err.to_string()),
            )
        })?;
        Ok(json!({
            "inviteCreated": true,
            "inviteId": invite.invite_id,
            "expiresAt": invite.expires_at,
            "invite": invite,
            "ttlSeconds": 120,
            "hostMachine": local_machine_name,
            "hostNodeId": local_node_id,
            "fingerprint": fingerprint,
        }))
    })
    .await
}

pub(crate) async fn handle_answer_phone_pairing(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let decoded: PenAnswerPhonePairingArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if let Err(msg) = validate_answer_phone_pairing(&decoded) {
        return invalid_params(msg);
    }
    let call = PenWrite {
        path: "pen.answer_phone_pairing",
        args: canonical_answer_phone_pairing_args(&decoded),
        reason: decoded.reason.as_deref(),
        client_request_id: &decoded.client_request_id,
    };
    gate_and_execute(host, caller, call, |resolved| async move {
        let ResolvedPairingAction::PhonePairingAnswer {
            pairing_id,
            invite_id,
            phone_name,
            platform,
            sas_code,
            accept,
            ..
        } = resolved
        else {
            return Err(resolve_error_to_surface(ResolveError::InvalidAction));
        };
        let phones = host
            .mesh_state()
            .phones()
            .get()
            .cloned()
            .ok_or_else(|| resolve_error_to_surface(ResolveError::PhonesUnavailable))?;
        phones.answer(&pairing_id, accept).await.map_err(|err| {
            refusal::precondition(
                "phone_pairing_answer_failed",
                scrub_pairing_secrets(&err.to_string()),
            )
        })?;
        Ok(json!({
            "answered": true,
            "pairingId": pairing_id,
            "inviteId": invite_id,
            "phoneName": phone_name,
            "platform": platform,
            "sasCode": sas_code,
            "accepted": accept,
        }))
    })
    .await
}

pub(crate) async fn handle_cancel_phone_invite(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let decoded: PenCancelPhoneInviteArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if let Err(msg) = validate_cancel_phone_invite(&decoded) {
        return invalid_params(msg);
    }
    let call = PenWrite {
        path: "pen.cancel_phone_invite",
        args: canonical_cancel_phone_invite_args(&decoded),
        reason: decoded.reason.as_deref(),
        client_request_id: &decoded.client_request_id,
    };
    gate_and_execute(host, caller, call, |resolved| async move {
        let ResolvedPairingAction::PhoneInviteCancel { invite_id, .. } = resolved else {
            return Err(resolve_error_to_surface(ResolveError::InvalidAction));
        };
        let phones = host
            .mesh_state()
            .phones()
            .get()
            .cloned()
            .ok_or_else(|| resolve_error_to_surface(ResolveError::PhonesUnavailable))?;
        phones.cancel_invite(&invite_id).await.map_err(|err| {
            refusal::precondition(
                "phone_invite_cancel_failed",
                scrub_pairing_secrets(&err.to_string()),
            )
        })?;
        Ok(json!({
            "cancelled": true,
            "inviteId": invite_id,
        }))
    })
    .await
}
