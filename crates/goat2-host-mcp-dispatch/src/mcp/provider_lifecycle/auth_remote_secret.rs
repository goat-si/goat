//! Sealed v2 remote provider credential delivery (`secret_envelopes/2` +
//! `ui_remote_panels.provider_secret_envelope/1` + Pen Lock).
//!
//! Relaxes `remote_api_key_local_only` strictly when ALL of the following hold:
//! 1. The route is NOT `hub_web_relayed` / `unverified` / `direct_unpinned_sas` / `local`.
//! 2. Pen Lock is independently verified ON on BOTH sender and target.
//! 3. Target advertises `ui_thread_control.secret_envelopes/2` AND
//!    `ui_remote_panels.provider_secret_envelope/1` (v1 downgrade is hard-refused with
//!    `downgrade_refused`, never silently falling back).
//! 4. The target-signed v2 offer verifies against the Pen-handshake `peer_node_id` and exact
//!    `Binding` BEFORE the caller's `SecretRef` is consumed.

use std::time::Duration;

use goat2_contracts::{
    MachinePath, MachineRef, ProviderInstanceId, SecretAllowedCallers, SecretDurability,
    SecretEnvelopeReceipt,
};
use goat2_host_mesh::secret_intake::IntakeError;
use goat2_host_mesh::secret_intake::bound::{
    AllowedCallers, Binding, Durability, EnvelopeVersion, Sink, client as bound_client, wire,
};
use goat2_host_mesh::secret_route::{self, Viewer};
use goat2_host_peer::client::rpc_round_trip;
use goat2_host_peer::peer::MESH_CAP_UI_PROVIDER_SECRET_ENVELOPE;
use goat2_host_peer::rpc::{
    EnvelopeDevice, PeerRpcBody, ProviderSecretAnswerReply, ProviderSecretOpenReply,
    ProviderSecretOpenRequest, ProviderSecretTarget,
};
use goat2_host_ports::mcp::provider_lifecycle::ProviderAuthRespondArgs;
use goat2_host_ports::mcp::provider_secret::{
    compute_provider_secret_approval_hash, resolve_active_provider_secret_interaction,
};
use goat2_host_secrets::requests::{SecretRef, UseError};
use serde_json::json;

use crate::api::{Caller, ErrorCode, SurfaceResult, WsHost};
use crate::core::Host;

use super::audit_lifecycle;
use super::auth_shared::project_auth_state;
use super::check_wait;

const OFFER_TTL_MS: i64 = 5 * 60 * 1000;

#[allow(
    clippy::result_large_err,
    reason = "SurfaceResult is the crate-wide MCP response envelope returned by handlers"
)]
fn refuse_local_only(msg: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::PermissionDenied,
        "remote_api_key_local_only",
        msg,
        false,
    )
}

#[allow(
    clippy::result_large_err,
    reason = "SurfaceResult is the crate-wide MCP response envelope returned by handlers"
)]
fn extract_single_secret_ref(
    args: &ProviderAuthRespondArgs,
    terminal: bool,
) -> Result<(Option<&str>, &str), SurfaceResult> {
    if terminal {
        let Some(raw) = args.secret_ref.as_deref().filter(|s| !s.trim().is_empty()) else {
            return Err(SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "terminal_secret_ref requires secretRef.",
                false,
            ));
        };
        return Ok((Some("terminal"), raw));
    }
    if let Some(map) = &args.secret_refs {
        if map.len() != 1 {
            return Err(refuse_local_only(
                "Remote sealed provider delivery supports one bound credential field per envelope.",
            ));
        }
        let Some((field, raw)) = map.iter().next() else {
            return Err(refuse_local_only(
                "Remote sealed provider delivery requires a single secretRef.",
            ));
        };
        return Ok((Some(field.as_str()), raw.as_str()));
    }
    let Some(raw) = args.secret_ref.as_deref().filter(|s| !s.trim().is_empty()) else {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "secret_ref requires secretRef.",
            false,
        ));
    };
    Ok((args.field_name.as_deref(), raw))
}

/// Sealed v2 path for `provider.auth_respond` with `secret_ref` or `terminal_secret_ref`.
pub(super) async fn handle_sealed_remote_secret(
    host: &Host,
    caller: &Caller,
    args: ProviderAuthRespondArgs,
    remote: MachineRef,
) -> SurfaceResult {
    const PATH: &str = "provider.auth_respond";
    let terminal = args.response_kind == "terminal_secret_ref";

    // 1. Independently check sender's own Pen Lock and route trust BEFORE any remote fetch
    // (never permits hub_web_relayed or Pen-Lock-off hosts).
    let local_pen_locked = secret_route::pen_locked(&host.options().data_dir).await;
    let me_name = WsHost::this_machine(host).map_or_else(String::new, |m| m.name);
    let sender_route = secret_route::passed_on(
        Viewer::LocalWindow,
        &me_name,
        &remote.name,
        Some(&MachinePath::Relay),
        local_pen_locked,
    );
    if bound_client::check_sender_route(&sender_route).is_err() {
        return refuse_local_only(
            "Static API keys and terminal secrets require Pen Lock and secret_envelopes/2 to cross Pen 2. Enable Pen Lock on both machines, or enter API keys directly on the owning machine.",
        );
    }

    let Some(intake) = host.secret_intake().cloned() else {
        return refuse_local_only(
            "Sealed secret intake is unavailable on this machine; remote API key delivery is refused.",
        );
    };
    let Some(me) = intake.identity() else {
        return refuse_local_only(
            "This machine has no Pen identity for sealing v2 envelopes; remote API key delivery is refused.",
        );
    };
    let Some(secrets) = host.secret_requests() else {
        return SurfaceResult::err(
            ErrorCode::Unavailable,
            "secrets_unavailable",
            "SecretRequests service is not available on this host.",
            false,
        );
    };

    let (requested_field, raw_ref) = match extract_single_secret_ref(&args, terminal) {
        Ok(pair) => pair,
        Err(res) => return res,
    };

    // 2. Fetch remote providers & validate active remote flow BEFORE opening offer or burning ref.
    let (entries, actual_machine) =
        match crate::control::remote_settings::fetch_remote_providers(host, &remote).await {
            Ok(v) => v,
            Err(res) => return res,
        };
    let Some(entry) = entries
        .iter()
        .find(|e| e.instance_id.as_str() == args.instance_id)
    else {
        return SurfaceResult::err(
            ErrorCode::NotFound,
            "provider_not_found",
            format!(
                "Provider instance '{}' was not found on the remote host.",
                args.instance_id
            ),
            false,
        );
    };
    let actual_machine = &actual_machine;

    let resolved = match resolve_active_provider_secret_interaction(
        entry,
        &args.flow_id,
        args.interaction_id.as_deref(),
        requested_field,
        terminal,
    ) {
        Ok(r) => r,
        Err(msg) => {
            return SurfaceResult::err(ErrorCode::FailedPrecondition, "flow_not_found", msg, false);
        }
    };

    // 3. Fence and authorize write on Home before opening peer RPC.
    let gate_target = crate::control::remote_settings::gate_target(actual_machine);
    let fenced = match crate::control::gate::fence_and_authorize_write(
        host,
        caller,
        PATH,
        Some(&gate_target),
    )
    .await
    {
        Ok(g) => g,
        Err(res) => return res,
    };

    // 4. Open ONE peer stream, verify identity, check v2 anti-downgrade + provider_secret_envelope/1.
    let mut client = match crate::mcp::remote_dispatch::open_and_handshake_peer_rpc(
        host.mesh_state().remote_dispatch(),
        &actual_machine.node_id,
    )
    .await
    {
        Ok(c) => c,
        Err(res) => return res,
    };
    if client.peer_device_id != actual_machine.node_id {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "identity_changed",
            "The remote machine identity changed.",
            false,
        );
    }

    let now_ms = host.secret_now_ms();
    match intake.choose_envelope_version(&client.peer_node_id, |cap| client.supports(cap), now_ms) {
        Ok(EnvelopeVersion::V2) => {}
        Err(IntakeError::PeerDowngraded) => {
            let _ =
                tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
            audit_lifecycle(
                host,
                caller,
                PATH,
                Some(actual_machine),
                &args.instance_id,
                "downgrade_refused",
                json!({ "responseKind": args.response_kind }),
            );
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "downgrade_refused",
                "Remote peer previously advertised secret_envelopes/2 and no longer does; downgrade refused.",
                false,
            );
        }
        Ok(EnvelopeVersion::V1) | Err(_) => {
            let _ =
                tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
            return refuse_local_only(
                "Remote machine does not advertise secret_envelopes/2; static API keys cannot cross in plaintext or v1 envelopes.",
            );
        }
    }
    if !client.supports(MESH_CAP_UI_PROVIDER_SECRET_ENVELOPE) {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return refuse_local_only(
            "Remote machine does not advertise ui_remote_panels.provider_secret_envelope/1.",
        );
    }

    // 5. Build canonical Binding & request an offer from the target BEFORE consuming SecretRef.
    let offer_id = format!("psec_{}", uuid::Uuid::new_v4().simple());
    let approval_hash = compute_provider_secret_approval_hash(
        &offer_id,
        &client.peer_node_id,
        caller.thread_id.as_str(),
        &args.instance_id,
        &args.flow_id,
        &resolved.interaction_id,
        &resolved.field,
        &resolved.destination_origin,
        resolved.config_revision,
    );
    let durability = if terminal {
        Durability::Once
    } else {
        Durability::Keep
    };
    let wire_durability = if terminal {
        SecretDurability::Once
    } else {
        SecretDurability::Keep
    };
    let expected_binding = Binding {
        offer_id: offer_id.clone(),
        approval_offer_hash: approval_hash,
        sink: Sink::ProviderCredential {
            instance_id: args.instance_id.clone(),
            flow_id: args.flow_id.clone(),
            interaction_id: resolved.interaction_id.clone(),
            field: resolved.field.clone(),
            destination_origin: resolved.destination_origin.clone(),
        },
        config_revision: resolved.config_revision,
        durability,
        allowed_callers: AllowedCallers::PersonStarted,
    };

    let open_request = ProviderSecretOpenRequest {
        offer_id,
        approval_offer_hash: wire::hash32_to_wire(approval_hash),
        target: ProviderSecretTarget::ProviderCredential {
            instance_id: ProviderInstanceId::new(args.instance_id.clone()),
            flow_id: args.flow_id.clone(),
            interaction_id: resolved.interaction_id.clone(),
            field: resolved.field.clone(),
            terminal,
        },
        config_revision: resolved.config_revision,
        durability: wire_durability,
        allowed_callers: SecretAllowedCallers::PersonStarted {},
        approved_at_ms: now_ms,
        expires_at_ms: Some(now_ms.saturating_add(OFFER_TTL_MS)),
    };
    let device = Box::new(EnvelopeDevice {
        id: me.node_id(),
        sign_pub: wire::hash32_to_wire(*me.sign_pub()),
        proxied_hop: 0,
    });

    let deadline = client.deadline;
    let open_resp = match rpc_round_trip(
        &mut client,
        PeerRpcBody::OpenProviderSecret {
            request: Box::new(open_request.clone()),
            device: device.clone(),
        },
        deadline,
    )
    .await
    {
        Ok(resp) => resp,
        Err(res) => return res,
    };
    if !open_resp.ok {
        return open_resp.into_surface();
    }
    let open_reply: ProviderSecretOpenReply =
        match open_resp.value.and_then(|v| serde_json::from_value(v).ok()) {
            Some(r) => r,
            None => {
                return SurfaceResult::err(
                    ErrorCode::Internal,
                    "invalid_remote_response",
                    "Remote host returned an invalid secret intake offer.",
                    false,
                );
            }
        };
    // Verify target-reported route trust AND cryptographic offer signature + binding BEFORE burning ref!
    if bound_client::check_sender_route(&open_reply.route_trust).is_err() {
        return refuse_local_only(
            "Remote host reported an unverified or Pen-Lock-disabled secret route.",
        );
    }
    let verified_offer = match bound_client::verify_offer_wire(
        &open_reply.offer,
        &client.peer_node_id,
        &expected_binding,
    ) {
        Ok(v) => v,
        Err(_) => {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "invalid_secret_offer",
                "Remote secret intake offer failed host signature or binding verification.",
                false,
            );
        }
    };

    // 6. ONLY AFTER offer verification passes, consume SecretRef directly into the v2 sealed
    //    envelope without copying plaintext onto the heap.
    let secret_ref = SecretRef::new(raw_ref.to_owned());
    let sealed = match secrets
        .consume_provider_auth_secret_if(&secret_ref, &caller.thread_id, false, |val| {
            if terminal {
                if val.is_empty() || val.encode_utf16().count() > 4_096 {
                    return Err((
                        ErrorCode::InvalidRequest,
                        "invalid_secret_value",
                        "terminal input must be 1 to 4096 characters",
                    ));
                }
            } else if val.trim().is_empty() {
                return Err((
                    ErrorCode::InvalidRequest,
                    "invalid_secret_value",
                    "secret value must not be empty",
                ));
            }
            bound_client::seal_verified_wire(&verified_offer, &me, val.as_bytes()).map_err(|_| {
                (
                    ErrorCode::FailedPrecondition,
                    "secret_seal_failed",
                    "Could not seal provider credential into v2 envelope.",
                )
            })
        })
        .await
    {
        Ok(env) => env,
        Err(UseError::Fill((code, reason, msg))) => {
            return SurfaceResult::err(code, reason, msg, false);
        }
        Err(UseError::Secret(_)) => {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_secret_ref",
                "secretRef is unavailable, expired, or not permitted for provider authentication.",
                false,
            );
        }
    };

    // 7. Send AnswerProviderSecret over the same stream with its own dedicated deadline (longer
    //    than the target's 30s driver verification limit); NEVER auto-retry on unknown outcome.
    let key = crate::control::command_key(caller, PATH, &args.client_request_id);
    let answer_deadline = tokio::time::Instant::now() + Duration::from_secs(45);
    let answer_resp = match rpc_round_trip(
        &mut client,
        PeerRpcBody::AnswerProviderSecret {
            client_request_id: key,
            request: Box::new(open_request),
            envelope: Box::new(sealed),
            device,
        },
        answer_deadline,
    )
    .await
    {
        Ok(resp) => resp,
        Err(_) => {
            audit_lifecycle(
                host,
                caller,
                PATH,
                Some(actual_machine),
                &args.instance_id,
                "unknown_outcome",
                json!({ "responseKind": args.response_kind }),
            );
            return SurfaceResult::err(
                ErrorCode::UnknownOutcome,
                "unknown_outcome",
                "The remote machine did not confirm whether the sealed provider credential was stored before the connection closed or timed out. Check provider status on the remote machine before retrying; do not auto-retry.",
                false,
            );
        }
    };
    let peer_machine = client.peer_machine.clone();
    let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;

    if !answer_resp.ok {
        return answer_resp.into_surface();
    }
    let answer_reply: ProviderSecretAnswerReply = match answer_resp
        .value
        .and_then(|v| serde_json::from_value(v).ok())
    {
        Some(r) => r,
        None => {
            return SurfaceResult::err(
                ErrorCode::UnknownOutcome,
                "unknown_outcome",
                "Remote host returned an unreadable sealed secret receipt; verify state before retrying.",
                false,
            );
        }
    };

    match answer_reply.receipt {
        SecretEnvelopeReceipt::Accepted => {
            let Some(state) = answer_reply.auth_state.map(|s| *s) else {
                return SurfaceResult::err(
                    ErrorCode::UnknownOutcome,
                    "unknown_outcome",
                    "Remote host accepted the sealed secret without returning authState; check provider status before retrying.",
                    false,
                );
            };
            audit_lifecycle(
                host,
                caller,
                PATH,
                Some(&peer_machine),
                &args.instance_id,
                "ok",
                json!({ "responseKind": args.response_kind, "sealedV2": true, "phase": state.phase }),
            );
            drop(fenced);
            let state = check_wait::on_machine(host, &peer_machine, state).await;
            if let Some(refused) = check_wait::duplicate_account(host, &state, Some(&peer_machine))
            {
                audit_lifecycle(
                    host,
                    caller,
                    PATH,
                    Some(&peer_machine),
                    &args.instance_id,
                    "duplicate_account",
                    json!({}),
                );
                return refused;
            }
            SurfaceResult::ok(project_auth_state(
                host,
                &state,
                &entry.driver,
                true,
                Some(&peer_machine),
                None,
                false,
                "secret_envelope_v2",
            ))
        }
        SecretEnvelopeReceipt::Rejected => {
            audit_lifecycle(
                host,
                caller,
                PATH,
                Some(&peer_machine),
                &args.instance_id,
                "rejected",
                json!({ "responseKind": args.response_kind }),
            );
            SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "secret_envelope_rejected",
                "Remote host rejected the sealed secret envelope; nothing was stored.",
                false,
            )
        }
        SecretEnvelopeReceipt::UnknownOutcome => {
            audit_lifecycle(
                host,
                caller,
                PATH,
                Some(&peer_machine),
                &args.instance_id,
                "unknown_outcome",
                json!({ "responseKind": args.response_kind }),
            );
            SurfaceResult::err(
                ErrorCode::UnknownOutcome,
                "unknown_outcome",
                "Remote host could not confirm whether the sealed secret was stored; do not resend automatically.",
                false,
            )
        }
    }
}
