//! Execution and R4 `human_approval/1` verification driver for `pen.*` guided pairing MCP tools.

use chrono::{DateTime, SecondsFormat, Utc};
use goat2_contracts::human_approval::HUMAN_APPROVAL_PROTOCOL;
use goat2_host_mcp::human_approval_lease::{
    ExecutionOutcome, StartedExecution, human_approval_error_to_surface,
};
use goat2_host_ports::human_approval::{ActionRequest, HumanApprovalError};
use goat2_host_ports::mcp::pen_pairing::{
    HumanApprovalProof, PenAnswerPhonePairingArgs, PenCancelPhoneInviteArgs,
    PenCreatePhoneInviteArgs, PenPairMachineArgs, PenPhonePairingsArgs, PenUnpairMachineArgs,
    canonical_answer_phone_pairing_args, canonical_cancel_phone_invite_args,
    canonical_create_phone_invite_args, canonical_pair_machine_args, canonical_unpair_machine_args,
    scrub_pairing_secrets, validate_answer_phone_pairing, validate_cancel_phone_invite,
    validate_create_phone_invite, validate_pair_machine, validate_unpair_machine,
};
use serde_json::{Value, json};

use crate::api::{Caller, ErrorCode, Handoff, HandoffApproval, NextCall, SurfaceResult};
use crate::core::Host;

use super::policy::{ResolveError, ResolvedPairingAction, describe_resolved, resolve_action};
use super::summary::target_summary_json;
use super::{
    LocalUiInviteDelivery, build_requester, deliver_local_ui_invite, gate_for_host,
    has_local_ui_invite_listener, is_r4_guided_pairing_enabled,
};

fn invalid_params(msg: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::InvalidRequest,
        "invalid_params",
        scrub_pairing_secrets(&msg.into()),
        false,
    )
}

fn hex_bytes(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn rfc3339_ms(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .unwrap_or_else(Utc::now)
        .to_rfc3339_opts(SecondsFormat::Secs, true)
}

// discipline-allow: suppression-reason SurfaceResult is the canonical MCP handler error return type across goat2-host-mcp-dispatch
#[allow(clippy::result_large_err)]
fn check_caller_preconditions(
    host: &Host,
    caller: &Caller,
    path: &str,
    mutating: bool,
) -> Result<(), SurfaceResult> {
    if !host.caller_live(caller) {
        return Err(SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "no_active_run",
            "the calling run has ended, so nothing ran",
            false,
        ));
    }
    let Some(card) = host.store().card(&caller.thread_id) else {
        return Err(SurfaceResult::err(
            ErrorCode::NotFound,
            "thread_not_found",
            "calling thread not found",
            false,
        ));
    };
    if card.archived_at.is_some() {
        return Err(SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "thread_archived",
            "the calling thread is archived",
            false,
        ));
    }
    if mutating && host.card_in_plan_mode(&card) {
        return Err(crate::core::plan_mode_read_only_error(path));
    }
    Ok(())
}

fn resolve_error_to_surface(err: ResolveError) -> SurfaceResult {
    let (reason, message) = err.code_and_message();
    let code = match err {
        ResolveError::PenUnavailable | ResolveError::PhonesUnavailable => ErrorCode::Unavailable,
        ResolveError::LocalUiRequired => ErrorCode::FailedPrecondition,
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
    if let Err(res) = check_caller_preconditions(host, caller, "pen.phone_pairings", false) {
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

/// Core single-use R4 verification & execution gate shared by all mutating `pen.*` tools.
///
/// - NEVER bypasses in `RuntimeMode::FullAccess` or `RuntimeMode::Auto`.
/// - Refuses any `leaseId` attempt via `HumanApprovalGate::use_lease` (`approval_lease_not_allowed`).
/// - Without `human_approval`, issues a signed single-use R4 `ActionOffer` and returns
///   `SurfaceResult::NeedsHuman` without executing any mutation or generating any invite secret.
/// - With `human_approval`, verifies the single-use R4 offer + user-presence confirmation via
///   `HumanApprovalGate::approve` + `start`, re-resolves target state against the approved
///   `state_revision`, runs `execute_fn`, and records `finish` in the audit log.
// discipline-allow: suppression-reason internal R4 gate helper takes explicit typed arguments from the 5 pen.* handlers to keep call sites self-documenting
#[allow(clippy::too_many_arguments)]
async fn gate_and_execute_r4<F, Fut>(
    host: &Host,
    caller: &Caller,
    path: &'static str,
    canonical_args: Value,
    reason: Option<String>,
    lease_id: Option<String>,
    human_approval: Option<HumanApprovalProof>,
    requires_local_ui_sink: bool,
    execute_fn: F,
) -> SurfaceResult
where
    F: FnOnce(ResolvedPairingAction) -> Fut,
    Fut: std::future::Future<Output = Result<Value, SurfaceResult>>,
{
    if !is_r4_guided_pairing_enabled(host) {
        return SurfaceResult::err(
            ErrorCode::Unavailable,
            "r4_guided_pairing_disabled",
            "R4 guided pairing is disabled until the desktop/mobile confirmation popup (UCP PR-9) is enabled.",
            false,
        );
    }
    if let Err(res) = check_caller_preconditions(host, caller, path, true) {
        return res;
    }
    let _fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };

    if requires_local_ui_sink && !has_local_ui_invite_listener(host) {
        return resolve_error_to_surface(ResolveError::LocalUiRequired);
    }

    let resolved = match resolve_action(host, path, &canonical_args) {
        Ok(r) => r,
        Err(err) => return resolve_error_to_surface(err),
    };

    let gate = match gate_for_host(host) {
        Ok(g) => g,
        Err(err) => return resolve_error_to_surface(err),
    };
    let requester = build_requester(host, caller).await;
    let request = ActionRequest {
        requester,
        action: path.to_owned(),
        args: canonical_args.clone(),
    };

    // Explicitly reject any ScopedTaskLease attempt through the gate so the refusal is audited.
    if let Some(lease_id) = lease_id {
        let gate_for_lease = gate.clone();
        let res =
            tokio::task::spawn_blocking(move || gate_for_lease.use_lease(&lease_id, request)).await;
        return match res {
            Ok(Err(refusal)) => human_approval_error_to_surface(refusal),
            Ok(Ok(_)) => human_approval_error_to_surface(HumanApprovalError::LeaseNotAllowed),
            Err(_) => SurfaceResult::err(
                ErrorCode::Internal,
                "approval_gate_failed",
                "R4 approval check stopped unexpectedly.",
                false,
            ),
        };
    }

    // Scrub caller-supplied unverified reason before placing it into the signed offer.
    let scrubbed_reason = reason.map(|r| scrub_pairing_secrets(&r));

    // Without a verified single-use human confirmation, issue a signed R4 offer and stop.
    let Some(proof) = human_approval else {
        let gate_for_offer = gate.clone();
        let offer = match tokio::task::spawn_blocking(move || {
            gate_for_offer.issue_offer(&request, scrubbed_reason)
        })
        .await
        {
            Ok(Ok(offer)) => offer,
            Ok(Err(refusal)) => return human_approval_error_to_surface(refusal),
            Err(_) => {
                return SurfaceResult::err(
                    ErrorCode::Internal,
                    "approval_gate_failed",
                    "R4 approval offer could not be issued.",
                    false,
                );
            }
        };
        let offer_hash = hex_bytes(&offer.offer_hash());
        let (title, target_summary) = target_summary_json(&resolved);
        return SurfaceResult::NeedsHuman {
            handoff: Handoff {
                handoff_id: offer.offer_id.clone(),
                approval: Some(Box::new(HandoffApproval {
                    request_id: offer.offer_id.clone(),
                    approval_digest: offer_hash.clone(),
                })),
                kind: "human_approval_r4".to_owned(),
                title,
                state: "pending".to_owned(),
                expires_at: Some(rfc3339_ms(offer.expires_at_ms)),
                target_path: path.to_owned(),
            },
            next: Some(NextCall {
                after: "human_approval_r4".to_owned(),
                path: path.to_owned(),
                args: Some(json!({
                    "protocol": HUMAN_APPROVAL_PROTOCOL,
                    "riskClass": "R4",
                    "leasable": false,
                    "requiresUserPresence": true,
                    "confirmationMode": "in_app_confirmation",
                    "offer": offer,
                    "offerHash": offer_hash,
                    "target": target_summary,
                })),
            }),
            cell_abort: None,
        };
    };

    // Verify single-use R4 confirmation and start audited execution.
    let gate_for_verify = gate.clone();
    let started: StartedExecution = match tokio::task::spawn_blocking(move || {
        let permit = gate_for_verify.approve(&proof.offer, &proof.approval, request)?;
        gate_for_verify.start(permit)
    })
    .await
    {
        Ok(Ok(started)) => started,
        Ok(Err(refusal)) => return human_approval_error_to_surface(refusal),
        Err(_) => {
            return SurfaceResult::err(
                ErrorCode::Internal,
                "approval_gate_failed",
                "R4 approval verification stopped unexpectedly.",
                false,
            );
        }
    };

    // Re-resolve AFTER `start` and confirm `state_revision` matches the approved snapshot
    // (closing any TOCTOU window where an alias or binding moved between pre-check and start).
    let approved_rev = started.state_revision();
    let post_resolved = match resolve_action(host, path, &canonical_args) {
        Ok(r) if describe_resolved(&r).state_revision == approved_rev => r,
        _ => {
            finish_audited(started, ExecutionOutcome::Failed, path).await;
            return human_approval_error_to_surface(HumanApprovalError::StateChanged);
        }
    };

    if requires_local_ui_sink && !has_local_ui_invite_listener(host) {
        finish_audited(started, ExecutionOutcome::Failed, path).await;
        return resolve_error_to_surface(ResolveError::LocalUiRequired);
    }

    let outcome = execute_fn(post_resolved).await;
    let exec_outcome = if outcome.is_ok() {
        ExecutionOutcome::Succeeded
    } else {
        ExecutionOutcome::Failed
    };
    finish_audited(started, exec_outcome, path).await;
    match outcome {
        Ok(value) => SurfaceResult::ok(value),
        Err(err) => err,
    }
}

async fn finish_audited(started: StartedExecution, outcome: ExecutionOutcome, path: &str) {
    match tokio::task::spawn_blocking(move || started.finish(outcome)).await {
        Ok(Ok(())) => {}
        Ok(Err(err)) => {
            tracing::warn!(%path, code = err.code(), "R4 finish audit record could not be written");
        }
        Err(_) => {
            tracing::warn!(%path, "R4 finish audit task stopped unexpectedly");
        }
    }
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
    let needs_ui_sink = decoded.mode == "invite";
    let canonical = canonical_pair_machine_args(&decoded);
    gate_and_execute_r4(
        host,
        caller,
        "pen.pair_machine",
        canonical,
        decoded.reason,
        decoded.lease_id,
        decoded.human_approval,
        needs_ui_sink,
        |resolved| async move {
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
                            SurfaceResult::err(
                                ErrorCode::FailedPrecondition,
                                "machine_enable_failed",
                                msg,
                                false,
                            )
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
                        return Err(human_approval_error_to_surface(
                            HumanApprovalError::StateChanged,
                        ));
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
                        goat2_host_mesh::pen_links::Trust::Changed => Err(SurfaceResult::err(
                            ErrorCode::FailedPrecondition,
                            "identity_changed",
                            "The machine identity changed after confirmation; request a new R4 offer.",
                            false,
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
                    let invite = goat2_host_mesh::machine_invite::create_invite(
                        &host.options().data_dir,
                    )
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
                    let relay = invite.relay.clone();
                    let expires_at = invite.expires_at.clone();
                    let delivered = deliver_local_ui_invite(
                        host,
                        LocalUiInviteDelivery::Machine {
                            machine_label: machine_label.clone(),
                            invite,
                        },
                    );
                    if !delivered {
                        return Err(SurfaceResult::err(
                            ErrorCode::FailedPrecondition,
                            "invite_delivery_failed",
                            "The invite was created, but the local UI listener disconnected before receiving it.",
                            false,
                        ));
                    }
                    Ok(json!({
                        "inviteCreated": true,
                        "mode": "invite",
                        "machineLabel": machine_label,
                        "hubMachine": local_machine_name,
                        "hubNodeId": local_node_id,
                        "fingerprint": fingerprint,
                        "relay": relay,
                        "expiresAt": expires_at,
                        "ttlSeconds": goat2_host_mesh::machine_invite::INVITE_TTL.as_secs(),
                        "deliveredToLocalUi": true,
                        "secretRedacted": true,
                    }))
                }
                _ => Err(resolve_error_to_surface(ResolveError::InvalidAction)),
            }
        },
    )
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
    let canonical = canonical_unpair_machine_args(&decoded);
    gate_and_execute_r4(
        host,
        caller,
        "pen.unpair_machine",
        canonical,
        decoded.reason,
        decoded.lease_id,
        decoded.human_approval,
        false,
        |resolved| async move {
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
                            SurfaceResult::err(
                                ErrorCode::FailedPrecondition,
                                "machine_disable_failed",
                                msg,
                                false,
                            )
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
        },
    )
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
    let canonical = canonical_create_phone_invite_args();
    gate_and_execute_r4(
        host,
        caller,
        "pen.create_phone_invite",
        canonical,
        decoded.reason,
        decoded.lease_id,
        decoded.human_approval,
        true,
        |resolved| async move {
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
                SurfaceResult::err(
                    ErrorCode::FailedPrecondition,
                    "phone_invite_failed",
                    scrub_pairing_secrets(&err.to_string()),
                    false,
                )
            })?;
            let invite_id = invite.invite_id.clone();
            let expires_at = invite.expires_at.clone();
            if !deliver_local_ui_invite(host, LocalUiInviteDelivery::Phone(invite)) {
                let _ = phones.cancel_invite(&invite_id).await;
                return Err(SurfaceResult::err(
                    ErrorCode::FailedPrecondition,
                    "invite_delivery_failed",
                    "The phone invite was cancelled because the local UI listener disconnected before receiving it.",
                    false,
                ));
            }
            Ok(json!({
                "inviteCreated": true,
                "inviteId": invite_id,
                "expiresAt": expires_at,
                "ttlSeconds": 120,
                "hostMachine": local_machine_name,
                "hostNodeId": local_node_id,
                "fingerprint": fingerprint,
                "deliveredToLocalUi": true,
                "qrSecretRedacted": true,
            }))
        },
    )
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
    let canonical = canonical_answer_phone_pairing_args(&decoded);
    gate_and_execute_r4(
        host,
        caller,
        "pen.answer_phone_pairing",
        canonical,
        decoded.reason,
        decoded.lease_id,
        decoded.human_approval,
        false,
        |resolved| async move {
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
                SurfaceResult::err(
                    ErrorCode::FailedPrecondition,
                    "phone_pairing_answer_failed",
                    scrub_pairing_secrets(&err.to_string()),
                    false,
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
        },
    )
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
    let canonical = canonical_cancel_phone_invite_args(&decoded);
    gate_and_execute_r4(
        host,
        caller,
        "pen.cancel_phone_invite",
        canonical,
        decoded.reason,
        decoded.lease_id,
        decoded.human_approval,
        false,
        |resolved| async move {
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
                SurfaceResult::err(
                    ErrorCode::FailedPrecondition,
                    "phone_invite_cancel_failed",
                    scrub_pairing_secrets(&err.to_string()),
                    false,
                )
            })?;
            Ok(json!({
                "cancelled": true,
                "inviteId": invite_id,
            }))
        },
    )
    .await
}
