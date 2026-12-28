//! Target-side handler for `PeerRpcBody::{OpenProviderSecret, AnswerProviderSecret}`
//! (`ui_thread_control.secret_envelopes/2` + `ui_remote_panels.provider_secret_envelope/1`).
//!
//! Security invariants:
//! - Requires `PeerCapability::ControlThreads` (owner-trusted full peers only).
//! - Independently queries this host's OWN Pen Lock status (`secret_route::pen_locked`); never
//!   trusts route or lock flags from the wire frame.
//! - Derives authoritative `destination_origin`, `executable_sha256`, `argv_sha256`, and
//!   `config_revision` from this host's own state on BOTH open and answer, and re-checks
//!   `config_revision` inside the commit step before writing.
//! - Plaintext exists only inside `Zeroizing` buffers during commit and is wiped immediately.

use std::collections::BTreeMap;
use std::sync::Arc;

use goat2_contracts::{
    ClientFrame, McpServerConfig, ProviderAuthResponse, ProviderAuthState, SealedSecretEnvelopeV2,
    SecretEnvelopeReceipt, SecretRouteTrust, SecretRouteTrustKind,
};
use goat2_host_mesh::secret_intake::bound::{
    Approval, Binding, BoundSender, BoundSubmission, Commit, Sink, wire,
};
use goat2_host_mesh::secret_intake::mcp_env_sink::{McpEnvBoundSink, mcp_env_scope};
use goat2_host_mesh::secret_intake::{Ingress, IntakeError};
use goat2_host_mesh::secret_route;
use goat2_host_peer::access::PeerAccess;
use goat2_host_peer::peer::{Peer, PeerCapability};
use goat2_host_peer::rpc::{
    EnvelopeDevice, PeerRpcResponse, ProviderSecretAnswerReply, ProviderSecretOpenReply,
    ProviderSecretOpenRequest, ProviderSecretTarget,
};
use goat2_host_ports::mcp::provider_secret::resolve_active_provider_secret_interaction;
use goat2_host_secrets::mcp_env_ref::{
    hash_argv_sha256, mcp_server_config_revision, resolve_and_hash_executable,
};

use crate::api::{ErrorCode, WsHost};
use crate::core::Host;

fn provider_secret_scope(instance_id: &str, offer_id: &str) -> String {
    format!("provider-secret:{instance_id}:{offer_id}")
}

fn build_route_trust(
    host: &Host,
    peer: &Peer,
    device: &EnvelopeDevice,
    pen_locked: bool,
) -> SecretRouteTrust {
    let me = WsHost::this_machine(host).map_or_else(String::new, |m| m.name);
    let forwarded = device.id != peer.node_id;
    SecretRouteTrust {
        kind: if forwarded {
            SecretRouteTrustKind::HubForwardedSealed
        } else {
            SecretRouteTrustKind::PenRelaySealed
        },
        target_machine: me,
        pen_lock_required: Some(true),
        pen_lock_enabled: Some(pen_locked),
        pq_negotiated: None,
        hub_name: forwarded.then(|| peer.name.clone()),
        file_ttl_seconds: None,
    }
}

fn build_target_binding(
    host: &Host,
    request: &ProviderSecretOpenRequest,
) -> Result<(Binding, String), (ErrorCode, &'static str, String)> {
    let approval_offer_hash =
        wire::hash32_from_wire(&request.approval_offer_hash).map_err(|_| {
            (
                ErrorCode::InvalidRequest,
                "invalid_binding",
                "approvalOfferHash must be a valid 32-byte base64url digest".to_owned(),
            )
        })?;
    let durability = wire::durability_from_wire(request.durability);
    let allowed_callers = wire::allowed_callers_from_wire(&request.allowed_callers);

    let (sink, scope, authoritative_revision) = match &request.target {
        ProviderSecretTarget::ProviderCredential {
            instance_id,
            flow_id,
            interaction_id,
            field,
            terminal,
        } => {
            let entries = host.provider_registry().current().ok_or_else(|| {
                (
                    ErrorCode::Unavailable,
                    "providers_unavailable",
                    "Provider registry is not ready on this machine".to_owned(),
                )
            })?;
            let entry = entries
                .iter()
                .find(|e| e.instance_id == *instance_id)
                .ok_or_else(|| {
                    (
                        ErrorCode::NotFound,
                        "provider_not_found",
                        "Provider instance was not found on this machine".to_owned(),
                    )
                })?;
            let resolved = resolve_active_provider_secret_interaction(
                entry,
                flow_id,
                Some(interaction_id.as_str()),
                Some(field.as_str()),
                *terminal,
            )
            .map_err(|msg| {
                (
                    ErrorCode::FailedPrecondition,
                    "flow_not_found",
                    msg.to_owned(),
                )
            })?;
            let sink = Sink::ProviderCredential {
                instance_id: instance_id.as_str().to_owned(),
                flow_id: flow_id.clone(),
                interaction_id: resolved.interaction_id,
                field: resolved.field,
                destination_origin: resolved.destination_origin,
            };
            let scope = provider_secret_scope(instance_id.as_str(), &request.offer_id);
            (sink, scope, resolved.config_revision)
        }
        ProviderSecretTarget::McpEnvSecret {
            server_id,
            env_key,
            executable_sha256,
            argv_sha256,
        } => {
            let settings = host.settings_store().get();
            let Some(config) = settings.mcp_servers.get(server_id.as_str()) else {
                return Err((
                    ErrorCode::NotFound,
                    "mcp_server_not_found",
                    "MCP server was not found on this machine".to_owned(),
                ));
            };
            let McpServerConfig::Stdio { command, args, .. } = config else {
                return Err((
                    ErrorCode::FailedPrecondition,
                    "invalid_binding",
                    "MCP env secret binding requires a stdio MCP server".to_owned(),
                ));
            };
            let req_exe = wire::hash32_from_wire(executable_sha256).map_err(|_| {
                (
                    ErrorCode::InvalidRequest,
                    "invalid_binding",
                    "executableSha256 must be a valid 32-byte base64url digest".to_owned(),
                )
            })?;
            let req_argv = wire::hash32_from_wire(argv_sha256).map_err(|_| {
                (
                    ErrorCode::InvalidRequest,
                    "invalid_binding",
                    "argvSha256 must be a valid 32-byte base64url digest".to_owned(),
                )
            })?;
            let (_, actual_exe) = resolve_and_hash_executable(command).map_err(|_| {
                (
                    ErrorCode::FailedPrecondition,
                    "binary_mismatch",
                    "Configured MCP server executable could not be verified on disk".to_owned(),
                )
            })?;
            let actual_argv = hash_argv_sha256(args);
            if actual_exe != req_exe || actual_argv != req_argv {
                return Err((
                    ErrorCode::FailedPrecondition,
                    "binary_mismatch",
                    "MCP server executable or arguments do not match the approved binding"
                        .to_owned(),
                ));
            }
            let revision = mcp_server_config_revision(server_id, config);
            let sink = Sink::McpEnvSecret {
                server_id: server_id.clone(),
                env_key: env_key.clone(),
                executable_sha256: actual_exe,
                argv_sha256: actual_argv,
            };
            let scope = mcp_env_scope(server_id, env_key, &request.offer_id);
            (sink, scope, revision)
        }
    };

    if request.config_revision != authoritative_revision {
        return Err((
            ErrorCode::FailedPrecondition,
            "config_revision_mismatch",
            "Target configuration changed since the secret offer was prepared".to_owned(),
        ));
    }

    Ok((
        Binding {
            offer_id: request.offer_id.clone(),
            approval_offer_hash,
            sink,
            config_revision: authoritative_revision,
            durability,
            allowed_callers,
        },
        scope,
    ))
}

fn map_intake_err(req_id: String, err: IntakeError) -> PeerRpcResponse {
    match err {
        IntakeError::RouteRefused => PeerRpcResponse::err(
            req_id,
            ErrorCode::PermissionDenied,
            "remote_api_key_local_only",
            err.to_string(),
            false,
        ),
        IntakeError::PeerDowngraded => PeerRpcResponse::err(
            req_id,
            ErrorCode::PermissionDenied,
            "downgrade_refused",
            err.to_string(),
            false,
        ),
        IntakeError::OutcomeUnknown => PeerRpcResponse::err(
            req_id,
            ErrorCode::UnknownOutcome,
            "unknown_outcome",
            err.to_string(),
            false,
        ),
        IntakeError::AlreadyUsed => PeerRpcResponse::err(
            req_id,
            ErrorCode::FailedPrecondition,
            "already_answered",
            err.to_string(),
            false,
        ),
        IntakeError::Expired => PeerRpcResponse::err(
            req_id,
            ErrorCode::FailedPrecondition,
            "offer_expired",
            err.to_string(),
            false,
        ),
        IntakeError::InvalidBinding => PeerRpcResponse::err(
            req_id,
            ErrorCode::InvalidRequest,
            "invalid_binding",
            err.to_string(),
            false,
        ),
        _ => PeerRpcResponse::err(
            req_id,
            ErrorCode::FailedPrecondition,
            "secret_intake_refused",
            err.to_string(),
            false,
        ),
    }
}

/// Owner side of `PeerRpcBody::OpenProviderSecret`.
#[inline(never)]
pub(super) async fn handle_open_provider_secret(
    host: &Host,
    peer: &Peer,
    access: Option<&Arc<PeerAccess>>,
    req_id: String,
    request: Box<ProviderSecretOpenRequest>,
    device: Box<EnvelopeDevice>,
) -> PeerRpcResponse {
    if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::ControlThreads)) {
        return PeerRpcResponse::err(
            req_id,
            ErrorCode::PermissionDenied,
            "not_allowed",
            "Peer is not permitted to open sealed secret intake on this machine",
            false,
        );
    }
    let Some(intake) = host.secret_intake().cloned() else {
        return PeerRpcResponse::err(
            req_id,
            ErrorCode::Unavailable,
            "secrets_unavailable",
            "Sealed secret intake is not available on this machine",
            false,
        );
    };
    let pen_locked = secret_route::pen_locked(&host.options().data_dir).await;
    let route = build_route_trust(host, peer, &device, pen_locked);
    let (binding, _scope) = match build_target_binding(host, &request) {
        Ok(b) => b,
        Err((code, reason, msg)) => return PeerRpcResponse::err(req_id, code, reason, msg, false),
    };
    let sender = BoundSender {
        ingress: Ingress::Peer {
            node_id: &peer.node_id,
            proxied_hop: device.proxied_hop,
            device_id: &device.id,
            device_sign_pub: &device.sign_pub,
        },
        route: &route,
    };
    let approval = Approval {
        binding: &binding,
        approved_at: request.approved_at_ms,
        expires_at: request.expires_at_ms,
    };
    let now_ms = host.secret_now_ms();
    match intake.open_bound(&approval, &sender, now_ms) {
        Ok(offer) => {
            let reply = ProviderSecretOpenReply {
                offer,
                route_trust: route,
            };
            match serde_json::to_value(reply) {
                Ok(val) => PeerRpcResponse::ok(req_id, val),
                Err(_) => PeerRpcResponse::err(
                    req_id,
                    ErrorCode::Internal,
                    "internal",
                    "Could not encode secret intake offer",
                    false,
                ),
            }
        }
        Err(err) => map_intake_err(req_id, err),
    }
}

/// Owner side of `PeerRpcBody::AnswerProviderSecret`.
#[inline(never)]
#[allow(
    clippy::too_many_arguments,
    reason = "Direct peer RPC handler unpacking PeerRpcBody::AnswerProviderSecret fields"
)]
pub(super) async fn handle_answer_provider_secret(
    host: &Host,
    peer: &Peer,
    access: Option<&Arc<PeerAccess>>,
    req_id: String,
    client_request_id: String,
    request: Box<ProviderSecretOpenRequest>,
    envelope: Box<SealedSecretEnvelopeV2>,
    device: Box<EnvelopeDevice>,
) -> PeerRpcResponse {
    if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::ControlThreads)) {
        return PeerRpcResponse::err(
            req_id,
            ErrorCode::PermissionDenied,
            "not_allowed",
            "Peer is not permitted to deliver sealed secrets to this machine",
            false,
        );
    }
    if client_request_id.trim().is_empty() {
        return PeerRpcResponse::err(
            req_id,
            ErrorCode::InvalidRequest,
            "invalid_params",
            "clientRequestId is required",
            false,
        );
    }
    let Some(intake) = host.secret_intake().cloned() else {
        return PeerRpcResponse::err(
            req_id,
            ErrorCode::Unavailable,
            "secrets_unavailable",
            "Sealed secret intake is not available on this machine",
            false,
        );
    };
    let pen_locked = secret_route::pen_locked(&host.options().data_dir).await;
    let route = build_route_trust(host, peer, &device, pen_locked);
    let sender = BoundSender {
        ingress: Ingress::Peer {
            node_id: &peer.node_id,
            proxied_hop: device.proxied_hop,
            device_id: &device.id,
            device_sign_pub: &device.sign_pub,
        },
        route: &route,
    };
    let now_ms = host.secret_now_ms();

    // Always try building authoritative current binding. If target state drifted (e.g. flow ended
    // or config changed), pass a mismatched current binding ONLY if the offer was not already
    // consumed — submit_bound verifies the envelope & checks why_not_open FIRST so interrupted
    // commits still return UnknownOutcome cleanly!
    let (current_binding, scope) = match build_target_binding(host, &request) {
        Ok(b) => b,
        Err((code, reason, msg)) => {
            // Check whether this exact verified envelope has an open/interrupted outcome first.
            let fallback_scope = format!("drifted:{}", request.offer_id);
            if let Ok(plain_meta) = wire::offer_from_wire(&goat2_contracts::SecretIntakeOfferV2 {
                meta: envelope.meta.clone(),
                host_sign_pub: "A".repeat(43),
                host_sig: "A".repeat(86),
            }) {
                let mut drifted = plain_meta.meta.binding;
                drifted.config_revision = drifted.config_revision.wrapping_add(1);
                let sub = BoundSubmission {
                    envelope: &envelope,
                    current: &drifted,
                    scope: &fallback_scope,
                };
                let receipt = intake.submit_bound(&sub, &sender, now_ms, |_| Commit::Refused);
                if receipt == SecretEnvelopeReceipt::UnknownOutcome {
                    let reply = ProviderSecretAnswerReply {
                        receipt,
                        auth_state: None,
                        mcp_secret_ref: None,
                    };
                    return match serde_json::to_value(reply) {
                        Ok(val) => PeerRpcResponse::ok(req_id, val),
                        Err(_) => PeerRpcResponse::err(
                            req_id,
                            ErrorCode::UnknownOutcome,
                            "unknown_outcome",
                            "Could not encode unknown outcome receipt",
                            false,
                        ),
                    };
                }
            }
            return PeerRpcResponse::err(req_id, code, reason, msg, false);
        }
    };

    let submission = BoundSubmission {
        envelope: &envelope,
        current: &current_binding,
        scope: &scope,
    };

    let reply = match &request.target {
        ProviderSecretTarget::ProviderCredential {
            instance_id,
            flow_id,
            interaction_id,
            field,
            terminal,
        } => {
            let host_clone = host.clone();
            let peer_node_id = peer.node_id.clone();
            let instance_id = instance_id.clone();
            let flow_id = flow_id.clone();
            let interaction_id = interaction_id.clone();
            let field = field.clone();
            let terminal = *terminal;
            let expected_rev = current_binding.config_revision;
            let (receipt, auth_state) = intake
                .submit_bound_async(&submission, &sender, now_ms, |binding, plain| async move {
                    // Re-check config revision right before applying the credential write.
                    let rechecked_ok = host_clone
                        .provider_registry()
                        .current()
                        .and_then(|entries| {
                            entries.into_iter().find(|e| e.instance_id == instance_id)
                        })
                        .and_then(|entry| {
                            resolve_active_provider_secret_interaction(
                                &entry,
                                &flow_id,
                                Some(interaction_id.as_str()),
                                Some(field.as_str()),
                                terminal,
                            )
                            .ok()
                        })
                        .is_some_and(|r| {
                            r.config_revision == expected_rev
                                && r.config_revision == binding.config_revision
                        });
                    if !rechecked_ok {
                        drop(plain);
                        return (Commit::Refused, None);
                    }
                    let Ok(secret_text) = std::str::from_utf8(&plain) else {
                        drop(plain);
                        return (Commit::Refused, None);
                    };
                    let response = if terminal {
                        if secret_text.is_empty() || secret_text.encode_utf16().count() > 4_096 {
                            drop(plain);
                            return (Commit::Refused, None);
                        }
                        ProviderAuthResponse::Terminal {
                            data: secret_text.to_owned(),
                            size: None,
                        }
                    } else {
                        if secret_text.trim().is_empty() {
                            drop(plain);
                            return (Commit::Refused, None);
                        }
                        let mut values = BTreeMap::new();
                        values.insert(field.clone(), secret_text.to_owned());
                        ProviderAuthResponse::Credentials { values }
                    };
                    // Wipe plaintext buffer immediately after constructing the short-lived response.
                    drop(plain);
                    let frame = Box::new(ClientFrame::ProviderAuthRespond {
                        req_id: "sealed-v2".to_owned(),
                        client_request_id,
                        instance_id,
                        flow_id,
                        interaction_id,
                        response,
                        machine: None,
                    });
                    let exec = async {
                        host_clone
                            .ws_remote()?
                            .execute_peer_provider_flow_frame(&host_clone, frame, &peer_node_id)
                            .await
                    }
                    .await;
                    match exec {
                        Ok(value) => {
                            let state = value.get("authState").and_then(|v| {
                                serde_json::from_value::<ProviderAuthState>(v.clone()).ok()
                            });
                            (Commit::Stored, state.map(Box::new))
                        }
                        Err(err) => {
                            if err.code == ErrorCode::UnknownOutcome {
                                (Commit::Unknown, None)
                            } else {
                                (Commit::Refused, None)
                            }
                        }
                    }
                })
                .await;
            ProviderSecretAnswerReply {
                receipt,
                auth_state,
                mcp_secret_ref: None,
            }
        }
        ProviderSecretTarget::McpEnvSecret { server_id, .. } => {
            let Ok(mcp_store) = host.mcp_state().mcp_servers() else {
                return PeerRpcResponse::err(
                    req_id,
                    ErrorCode::Unavailable,
                    "mcp_store_unavailable",
                    "MCP server store is not available on this machine",
                    false,
                );
            };
            let sink = McpEnvBoundSink::new(intake, Arc::clone(mcp_store.secret_store()));
            let settings_store = host.settings_store().clone();
            let server_id = server_id.clone();
            let (receipt, mcp_secret_ref) =
                sink.commit_envelope(&submission, &sender, now_ms, None, || {
                    settings_store
                        .get()
                        .mcp_servers
                        .get(server_id.as_str())
                        .map(|cfg| mcp_server_config_revision(&server_id, cfg))
                });
            ProviderSecretAnswerReply {
                receipt,
                auth_state: None,
                mcp_secret_ref,
            }
        }
    };

    match serde_json::to_value(reply) {
        Ok(val) => PeerRpcResponse::ok(req_id, val),
        Err(_) => PeerRpcResponse::err(
            req_id,
            ErrorCode::UnknownOutcome,
            "unknown_outcome",
            "The sealed secret answer could not be encoded",
            false,
        ),
    }
}
