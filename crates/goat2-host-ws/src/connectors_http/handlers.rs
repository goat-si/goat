//! The changes a person makes to connectors: install, update, uninstall, restart, approvals, tiers and vault secrets.
//! Each one goes through [admit] first: the caller, then this machine, then the body.

use axum::body::Body;
use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use goat2_contracts::{
    ConnectorAccountRef, ConnectorApprovalDecisionRequest, ConnectorOnboardingState,
    ConnectorPlacement, ConnectorTier, is_valid_connector_account_id, is_valid_connector_id,
};
use goat2_host_ports::connectors::ConnectorService;
use goat2_host_ports::connectors::catalog::{find_catalog_entry, reserves_server_name};
use goat2_host_ports::connectors::declarative::TemplateConfig;
use goat2_host_ports::connectors::provenance::ApprovalActor;
use goat2_host_ports::connectors::registry::RegistryError;
use serde::Deserialize;
use serde_json::json;

use super::{
    ConnectorsHttpState, admit, import, mcp_server_input_for_record, service_or_503, transfer,
};
use crate::account_http::json_response;
use crate::http_common::{HttpAnswer, error_json, finish_no_store as finish, ok_json};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstallRequest {
    preset_id: String,
    #[serde(default)]
    machine_id: Option<String>,
    /// What a declarative connector needs from the person: an address for a template, a tenant for Microsoft 365.
    #[serde(default)]
    config: Option<TemplateConfig>,
}

pub(super) async fn post_install(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> HttpAnswer {
    let req: InstallRequest = admit(&s, &headers, query.as_deref(), body).await?;
    let svc = service_or_503(&s, &headers)?;
    if goat2_host_ports::connectors::catalog::find_catalog_entry(&req.preset_id)
        .is_some_and(|entry| entry.unavailable_reason.is_some())
    {
        return Ok(error_json(
            &s,
            &headers,
            StatusCode::BAD_REQUEST,
            "connector_unavailable",
            "This app cannot be connected yet.",
        ));
    }
    let taken = import::configured_servers(&s);
    if find_catalog_entry(&req.preset_id).is_some_and(|e| e.tier == ConnectorTier::Tier2Declarative)
    {
        if req
            .machine_id
            .as_deref()
            .is_some_and(|m| !m.trim().is_empty())
        {
            return Ok(error_json(
                &s,
                &headers,
                StatusCode::BAD_REQUEST,
                "machine_not_supported",
                "This connector runs on the machine it is installed on. Install it from that machine.",
            ));
        }
        let config = req.config.unwrap_or_default();
        let response = match svc.install_builtin(&req.preset_id, &config, &taken) {
            Ok(record) => import::register(&s, &svc, record).await,
            Err(refusal) => import::refusal_response(&refusal),
        };
        return Ok(finish(&s, &headers, response));
    }
    // A server the person configured before GOAT had a connector of this name is not replaced.
    if taken.contains(&req.preset_id)
        && !reserves_server_name(&req.preset_id)
        && svc.registry.get(&req.preset_id).is_none()
    {
        return Ok(error_json(
            &s,
            &headers,
            StatusCode::CONFLICT,
            "name_in_use",
            &format!(
                "An MCP server named '{}' is configured. Rename or remove it first.",
                req.preset_id
            ),
        ));
    }
    let placement = match req.machine_id {
        Some(m) if !m.trim().is_empty() => ConnectorPlacement::MachineBound { machine_id: m },
        _ => ConnectorPlacement::RemoteUrl,
    };
    let before = svc.registry.get(&req.preset_id);
    let answer = match svc.install_from_catalog_human(&req.preset_id, placement) {
        Ok(rec) => {
            // P1-5: Register the MCP server in host `settings.mcp_servers` synchronously; if
            // upsert fails, roll back the registry install and return the error to the UI.
            if let Some(server) = mcp_server_input_for_record(&rec) {
                let rid = format!("conn-install-{}", uuid::Uuid::new_v4().simple());
                if let Err(err) = s
                    .host
                    .command(goat2_contracts::ClientFrame::UpsertMcpServer {
                        req_id: rid.clone(),
                        client_request_id: rid,
                        name: rec.id.clone(),
                        server,
                        machine: None,
                    })
                    .await
                {
                    let undone = match before {
                        Some(before) => svc.registry.upsert(before).map(drop),
                        None => svc.registry.remove(&rec.id).map(drop),
                    };
                    if let Err(rm_err) = undone {
                        tracing::error!(connector = %rec.id, %rm_err, "failed to roll back connector install after MCP upsert failure");
                    }
                    return Ok(finish(
                        &s,
                        &headers,
                        transfer::save_failure(&err, "mcp_upsert_failed"),
                    ));
                }
            }
            ok_json(&s, &headers, json!({ "connector": rec }))
        }
        Err(RegistryError::NotInstallable(id)) => error_json(
            &s,
            &headers,
            StatusCode::BAD_REQUEST,
            "builtin_integration_not_installable",
            &format!(
                "'{id}' is a built-in GOAT integration; configure it from Settings instead of installing a duplicate external MCP server."
            ),
        ),
        Err(err) => error_json(
            &s,
            &headers,
            StatusCode::BAD_REQUEST,
            "install_failed",
            &err.to_string(),
        ),
    };
    Ok(answer)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateRequest {
    connector_id: String,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    reconsent: bool,
    #[serde(default)]
    expected_surface_hash: Option<String>,
    #[serde(default)]
    custom_instructions: Option<String>,
    #[serde(default)]
    account_action: Option<AccountAction>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum AccountAction {
    #[serde(rename_all = "camelCase")]
    AddOrRename { account_id: String, label: String },
    #[serde(rename_all = "camelCase")]
    SetDefault { account_id: String },
    #[serde(rename_all = "camelCase")]
    Remove { account_id: String },
}

pub(super) async fn post_update(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> HttpAnswer {
    let req: UpdateRequest = admit(&s, &headers, query.as_deref(), body).await?;
    let svc = service_or_503(&s, &headers)?;
    let Some(mut rec) = svc.registry.get(&req.connector_id) else {
        return Ok(error_json(
            &s,
            &headers,
            StatusCode::NOT_FOUND,
            "not_found",
            "Connector not found.",
        ));
    };
    if req.reconsent {
        if rec.onboarding_state == ConnectorOnboardingState::PendingApproval {
            return Ok(error_json(
                &s,
                &headers,
                StatusCode::FORBIDDEN,
                "approval_required",
                "Approve the pending install preview before re-consenting.",
            ));
        }
        let Some(expected_hash) = req
            .expected_surface_hash
            .as_deref()
            .map(str::trim)
            .filter(|h| !h.is_empty())
        else {
            return Ok(error_json(
                &s,
                &headers,
                StatusCode::BAD_REQUEST,
                "missing_surface_hash",
                "expectedSurfaceHash is required for re-consent.",
            ));
        };
        return Ok(match svc
            .registry
            .record_human_reconsent(&req.connector_id, expected_hash)
        {
            Ok(updated) => {
                svc.mark_cached_tools_consented(&req.connector_id, expected_hash);
                ok_json(&s, &headers, json!({ "connector": updated }))
            }
            Err(
                err @ (goat2_host_ports::connectors::registry::RegistryError::NotNeedsReconsent(_)
                | goat2_host_ports::connectors::registry::RegistryError::SurfaceHashMismatch {
                    ..
                }),
            ) => error_json(&s, &headers, StatusCode::CONFLICT, "reconsent_conflict", &err.to_string()),
            Err(err) => error_json(&s, &headers, StatusCode::BAD_REQUEST, "reconsent_failed", &err.to_string()),
        });
    }
    let enabled_changed = req.enabled.is_some();
    if let Some(enabled) = req.enabled {
        // Cannot activate a PendingApproval draft via generic update; use human approval endpoint.
        if enabled && rec.onboarding_state == ConnectorOnboardingState::PendingApproval {
            return Ok(error_json(
                &s,
                &headers,
                StatusCode::FORBIDDEN,
                "approval_required",
                "Approve the pending install preview before enabling.",
            ));
        }
        rec.enabled = enabled;
        if !enabled {
            svc.proxy_pool.evict_connector(&rec.id);
        }
    }
    if let Some(instr) = req.custom_instructions {
        let trimmed = instr.trim().to_owned();
        rec.custom_instructions = (!trimmed.is_empty()).then_some(trimmed);
    }
    if let Some(act) = req.account_action {
        match act {
            AccountAction::AddOrRename { account_id, label } => {
                if !is_valid_connector_account_id(&account_id) {
                    return Ok(error_json(
                        &s,
                        &headers,
                        StatusCode::BAD_REQUEST,
                        "invalid_account_id",
                        "Invalid account ID.",
                    ));
                }
                if let Some(existing) = rec.accounts.iter_mut().find(|a| a.id == account_id) {
                    existing.label = label;
                } else {
                    let is_first = rec.accounts.is_empty();
                    rec.accounts.push(ConnectorAccountRef {
                        id: account_id,
                        label,
                        auth_kind: "oauth".to_owned(),
                        is_default: is_first,
                        needs_sign_in: true,
                    });
                }
            }
            AccountAction::SetDefault { account_id } => {
                for a in &mut rec.accounts {
                    a.is_default = a.id == account_id;
                }
            }
            AccountAction::Remove { account_id } => {
                // P1-10: Revoke the removed account's sealed OAuth record fail-closed BEFORE
                // removing metadata so re-adding the same ID can never resurrect old tokens.
                if let Some(api) = s.host.mcp_oauth_api()
                    && let Err(err) = api.revoke_account(&rec.id, Some(&account_id)).await
                {
                    return Ok(error_json(
                        &s,
                        &headers,
                        StatusCode::CONFLICT,
                        "oauth_revoke_failed",
                        err.message(),
                    ));
                }
                // Reload onboarding/health state written by `revoke_account` so removing the last
                // signed-in account never attempts to re-upsert stale `Connected` state.
                if let Some(latest) = svc.registry.get(&rec.id) {
                    rec.onboarding_state = latest.onboarding_state;
                    rec.health = latest.health;
                    rec.health_detail = latest.health_detail;
                }
                rec.accounts.retain(|a| a.id != account_id);
                svc.proxy_pool.evict_account(&rec.id, &account_id);
            }
        }
    }
    // P1-6: Use `PatchMcpServer` when toggling `enabled` so existing user headers & env secrets
    // are NEVER wiped out by an empty-map upsert.
    if enabled_changed {
        let rid = format!("conn-toggle-{}", uuid::Uuid::new_v4().simple());
        if let Err(err) = s
            .host
            .command(goat2_contracts::ClientFrame::PatchMcpServer {
                req_id: rid.clone(),
                client_request_id: rid,
                name: rec.id.clone(),
                enabled: Some(rec.enabled),
                remove_keys: Vec::new(),
                machine: None,
            })
            .await
            && err.code != goat2_contracts::AgentSurfaceErrorCode::NotFound
        {
            return Ok(finish(
                &s,
                &headers,
                transfer::save_failure(&err, "mcp_sync_failed"),
            ));
        }
    }
    Ok(match svc.registry.upsert(rec) {
        Ok(updated) => ok_json(&s, &headers, json!({ "connector": updated })),
        Err(err) => error_json(
            &s,
            &headers,
            StatusCode::BAD_REQUEST,
            "update_failed",
            &err.to_string(),
        ),
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConnectorIdRequest {
    connector_id: String,
}

pub(super) async fn post_uninstall(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> HttpAnswer {
    let req: ConnectorIdRequest = admit(&s, &headers, query.as_deref(), body).await?;
    let svc = service_or_503(&s, &headers)?;
    // P1-6: Propagate OAuth revoke failure so uninstall never deletes registry while live tokens stay.
    if let Some(api) = s.host.mcp_oauth_api()
        && let Err(code) = api.revoke(&req.connector_id).await
        && code != goat2_contracts::McpOAuthErrorCode::NotHttpServer
    {
        return Ok(error_json(
            &s,
            &headers,
            StatusCode::CONFLICT,
            "oauth_revoke_failed",
            code.message(),
        ));
    }
    // A record that cannot be read may have been a declarative one, so its secrets and package go too.
    let declarative = svc.registry.is_corrupt(&req.connector_id)
        || svc
            .registry
            .get(&req.connector_id)
            .is_some_and(|rec| rec.tier == ConnectorTier::Tier2Declarative);
    if declarative
        && let Some(api) = s.host.mcp_oauth_api()
        && let Err(code) = api.remove_connector_install_secrets(&req.connector_id)
    {
        return Ok(error_json(
            &s,
            &headers,
            StatusCode::CONFLICT,
            "secret_remove_failed",
            code.message(),
        ));
    }
    // P1-5: Clean up MCP server settings, proxy slots, and registry together.
    let rid = format!("conn-uninstall-{}", uuid::Uuid::new_v4().simple());
    if let Err(err) = s
        .host
        .command(goat2_contracts::ClientFrame::RemoveMcpServer {
            req_id: rid.clone(),
            client_request_id: rid,
            name: req.connector_id.clone(),
            machine: None,
        })
        .await
        && err.code != goat2_contracts::AgentSurfaceErrorCode::NotFound
    {
        return Ok(error_json(
            &s,
            &headers,
            StatusCode::BAD_REQUEST,
            "mcp_remove_failed",
            &err.message,
        ));
    }
    svc.proxy_pool.evict_connector(&req.connector_id);
    svc.health.reset(&req.connector_id);
    let preset = svc
        .registry
        .get(&req.connector_id)
        .and_then(|record| record.catalog_preset_id);
    let google = preset.unwrap_or_else(|| req.connector_id.clone());
    let removed = if declarative {
        svc.remove_declarative(&req.connector_id)
    } else {
        svc.registry.remove(&req.connector_id)
    };
    Ok(match removed {
        Ok(removed) => {
            let mut answer = json!({ "removed": removed });
            if goat2_contracts::google_workspace_connector(&google).is_some() {
                // Only the confirmed disconnect deletes conversation data (google_disconnect_http).
                answer["purged"] = json!(false);
                answer["remainingDataPendingPurge"] = json!(
                    svc.google_purges
                        .unpurged()
                        .iter()
                        .any(|pending| pending.connector_id == google)
                );
            }
            ok_json(&s, &headers, answer)
        }
        Err(err) => error_json(
            &s,
            &headers,
            StatusCode::BAD_REQUEST,
            "uninstall_failed",
            &err.to_string(),
        ),
    })
}

pub(super) async fn post_restart(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> HttpAnswer {
    let req: ConnectorIdRequest = admit(&s, &headers, query.as_deref(), body).await?;
    let svc = service_or_503(&s, &headers)?;
    let Some(rec) = svc.registry.get(&req.connector_id) else {
        return Ok(error_json(
            &s,
            &headers,
            StatusCode::NOT_FOUND,
            "not_found",
            "Connector not found.",
        ));
    };
    if !rec.enabled || rec.onboarding_state == ConnectorOnboardingState::PendingApproval {
        return Ok(error_json(
            &s,
            &headers,
            StatusCode::FORBIDDEN,
            "connector_not_approved",
            "Unapproved or disabled connector cannot be restarted.",
        ));
    }
    let evicted = svc.proxy_pool.evict_connector(&req.connector_id);
    svc.health.reset(&req.connector_id);
    Ok(ok_json(
        &s,
        &headers,
        json!({ "restarted": true, "evictedSlots": evicted }),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RevokeGrantRequest {
    grant_id: String,
}

pub(super) async fn post_revoke_grant(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> HttpAnswer {
    let req: RevokeGrantRequest = admit(&s, &headers, query.as_deref(), body).await?;
    let svc = service_or_503(&s, &headers)?;
    Ok(match svc.standing_grants.revoke_grant(&req.grant_id) {
        Ok(revoked) => ok_json(&s, &headers, json!({ "revoked": revoked })),
        Err(err) => error_json(
            &s,
            &headers,
            StatusCode::INTERNAL_SERVER_ERROR,
            "revoke_failed",
            &err.to_string(),
        ),
    })
}

/// Lane W2-B12: a 400 for a policy choice the host does not allow (nothing changed).
fn policy_400(err: &goat2_host_ports::connectors::tool_policy::ToolPolicyError) -> Response {
    let status = match err {
        goat2_host_ports::connectors::tool_policy::ToolPolicyError::Io(_) => {
            StatusCode::INTERNAL_SERVER_ERROR
        }
        _ => StatusCode::BAD_REQUEST,
    };
    json_response(
        status,
        json!({ "code": err.code(), "message": err.to_string() }),
    )
}

/// `POST /api/connectors/tool-tiers`: set or clear one per-tool approval tier.
pub(super) async fn post_tool_tier(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> HttpAnswer {
    let req: goat2_contracts::ConnectorToolTierUpdateRequest =
        admit(&s, &headers, query.as_deref(), body).await?;
    let svc = service_or_503(&s, &headers)?;
    let answer = match svc.set_tool_tier(&req.connector_id, &req.tool_name, req.tier) {
        Ok(()) => ok_json(&s, &headers, json!({ "updated": true })),
        Err(err) => finish(&s, &headers, policy_400(&err)),
    };
    Ok(answer)
}

/// `POST /api/connectors/default-write-tier`: the tier of write tools without their own.
pub(super) async fn post_default_write_tier(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> HttpAnswer {
    let req: goat2_contracts::ConnectorDefaultWriteTierRequest =
        admit(&s, &headers, query.as_deref(), body).await?;
    let svc = service_or_503(&s, &headers)?;
    Ok(match svc.tool_tiers.set_default_write_tier(req.tier) {
        Ok(()) => ok_json(&s, &headers, json!({ "updated": true })),
        Err(err) => finish(&s, &headers, policy_400(&err)),
    })
}

/// `POST /api/connectors/bot-readonly-allows/revoke`: remove one exact per-bot allow.
pub(super) async fn post_revoke_bot_read_only_allow(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> HttpAnswer {
    let req: goat2_contracts::BotReadOnlyAllowRevokeRequest =
        admit(&s, &headers, query.as_deref(), body).await?;
    let svc = service_or_503(&s, &headers)?;
    Ok(match svc.bot_read_only_allows.revoke(&req) {
        Ok(revoked) => ok_json(&s, &headers, json!({ "revoked": revoked })),
        Err(err) => finish(&s, &headers, policy_400(&err)),
    })
}

pub(super) async fn post_decide_approval(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> HttpAnswer {
    let req: ConnectorApprovalDecisionRequest = admit(&s, &headers, query.as_deref(), body).await?;
    let svc = service_or_503(&s, &headers)?;
    let now = ConnectorService::now_ms();
    // Lane W2-B12: a scope the card does not offer is a 400 before anything is consumed.
    if let Err(err) = svc.validate_decision_scope(&req.approval_id, req.approve, req.scope, now) {
        return Ok(error_json(
            &s,
            &headers,
            StatusCode::BAD_REQUEST,
            "approval_scope_not_offered",
            &err.to_string(),
        ));
    }
    let answer = match svc.decide_approval_with_scope(
        ApprovalActor::AuthenticatedHuman,
        &req.approval_id,
        &req.approval_hash,
        req.approve,
        now,
        req.scope,
    ) {
        Ok(outcome) => {
            // P1-5: If an InstallPreview was approved, register its MCP server in settings too.
            if let goat2_host_ports::connectors::provenance::ApprovalOutcome::Approved {
                connector_id,
                preview,
                ..
            } = &outcome
            {
                match preview.as_ref() {
                    goat2_contracts::ConnectorApprovalPreview::InstallPreview { .. } => {
                        if let Some(mut rec) = svc.registry.get(connector_id)
                            && let Some(server) = mcp_server_input_for_record(&rec)
                        {
                            let rid = format!("conn-approve-{}", uuid::Uuid::new_v4().simple());
                            if let Err(err) = s
                                .host
                                .command(goat2_contracts::ClientFrame::UpsertMcpServer {
                                    req_id: rid.clone(),
                                    client_request_id: rid,
                                    name: rec.id.clone(),
                                    server,
                                    machine: None,
                                })
                                .await
                            {
                                // P1-6 / A2-P1-3: Do not discard approved-install upsert errors;
                                // disable and propagate any persistence failure honestly.
                                rec.enabled = false;
                                rec.onboarding_state = ConnectorOnboardingState::Failed;
                                rec.health = goat2_contracts::ConnectorHealthStatus::Refused;
                                rec.health_detail = Some(err.message.clone());
                                if let Err(persist_err) = svc.registry.upsert(rec) {
                                    tracing::error!(connector = %connector_id, %persist_err, "failed persisting disabled fallback state after MCP upsert failure");
                                }
                                let (status, mut body) =
                                    transfer::save_failure_body(&err, "mcp_upsert_failed");
                                body["decided"] = json!(true);
                                body["approved"] = json!(false);
                                return Ok(finish(&s, &headers, json_response(status, body)));
                            }
                        }
                    }
                    goat2_contracts::ConnectorApprovalPreview::DraftToSend {
                        approval_id,
                        connector_id,
                        account_id,
                        effective_payload_hash,
                        policy_version,
                        ..
                    } => {
                        // P1-1: Execute the exact stored immutable Draft->Send payload ONCE upon
                        // clicking "Approve & send" (consuming its single-use receipt atomically).
                        if let Some(dispatch) = svc.take_pending_draft_dispatch(approval_id, now) {
                            let Some(api) = s.host.mcp_oauth_api() else {
                                return Ok(finish(
                                    &s,
                                    &headers,
                                    json_response(
                                        StatusCode::SERVICE_UNAVAILABLE,
                                        json!({
                                            "code": "oauth_unavailable",
                                            "message": "OAuth broker unavailable to dispatch approved send.",
                                            "decided": true,
                                            "approved": true,
                                            "sent": false
                                        }),
                                    ),
                                ));
                            };
                            if !svc.consume_dispatch_receipt_for_approval(
                                approval_id,
                                &dispatch.thread_id,
                                account_id,
                                connector_id,
                                effective_payload_hash,
                                *policy_version,
                                now,
                            ) {
                                return Ok(finish(
                                    &s,
                                    &headers,
                                    json_response(
                                        StatusCode::CONFLICT,
                                        json!({
                                            "code": "receipt_already_consumed",
                                            "message": "Approval receipt was already consumed or expired.",
                                            "decided": true,
                                            "approved": true,
                                            "sent": false
                                        }),
                                    ),
                                ));
                            }
                            return Ok(match api.execute_approved_draft_send(&dispatch).await {
                                Ok(result) => ok_json(
                                    &s,
                                    &headers,
                                    json!({
                                        "decided": true,
                                        "approved": true,
                                        "sent": true,
                                        "result": result
                                    }),
                                ),
                                Err(err) => finish(
                                    &s,
                                    &headers,
                                    json_response(
                                        StatusCode::BAD_GATEWAY,
                                        json!({
                                            "code": "draft_send_dispatch_failed",
                                            "message": err,
                                            "decided": true,
                                            "approved": true,
                                            "sent": false
                                        }),
                                    ),
                                ),
                            });
                        } else {
                            return Ok(finish(
                                &s,
                                &headers,
                                json_response(
                                    StatusCode::CONFLICT,
                                    json!({
                                        "code": "draft_dispatch_missing",
                                        "message": "Approved Draft-to-Send dispatch envelope was missing or expired; refusing silent success.",
                                        "decided": true,
                                        "approved": true,
                                        "sent": false
                                    }),
                                ),
                            ));
                        }
                    }
                    // Lane W2-B12: approving an external-action card issued a single-use receipt
                    // bound to its request id (and the exact allow or grant its scope asked for);
                    // the agent's identical retry spends it at dispatch.
                    goat2_contracts::ConnectorApprovalPreview::ExternalAction {
                        request_id,
                        ..
                    } => {
                        return Ok(ok_json(
                            &s,
                            &headers,
                            json!({
                                "decided": true,
                                "approved": true,
                                "requestId": request_id,
                                "scope": req.scope,
                            }),
                        ));
                    }
                }
            }
            ok_json(
                &s,
                &headers,
                json!({ "decided": true, "approved": matches!(outcome, goat2_host_ports::connectors::provenance::ApprovalOutcome::Approved { .. }) }),
            )
        }
        Err(err) => error_json(
            &s,
            &headers,
            StatusCode::CONFLICT,
            "approval_refused",
            &err.to_string(),
        ),
    };
    Ok(answer)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VaultSecretRequest {
    connector_id: String,
    slot_name: String,
    value: String,
}

pub(super) async fn post_vault_secret(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> HttpAnswer {
    let req: VaultSecretRequest = admit(&s, &headers, query.as_deref(), body).await?;
    if !is_valid_connector_id(&req.connector_id)
        || req.slot_name.trim().is_empty()
        || !req
            .slot_name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        || req.value.is_empty()
    {
        return Ok(error_json(
            &s,
            &headers,
            StatusCode::BAD_REQUEST,
            "invalid_secret_input",
            "Invalid connector secret slot or empty value.",
        ));
    }
    let key = match s.host.connectors_service() {
        Some(svc) => match svc.vault_key(&req.connector_id, &req.slot_name) {
            Ok(key) => key,
            Err(e) => {
                return Ok(error_json(
                    &s,
                    &headers,
                    StatusCode::BAD_REQUEST,
                    e.code(),
                    &e.to_string(),
                ));
            }
        },
        None => format!("connector-vault-{}-{}", req.connector_id, req.slot_name),
    };
    // P1-11: Seal BYO client secrets and connector vault secrets under the OS keychain / master
    // key via McpOAuthApi (AES-256-GCM, fail-closed if store locked), never plaintext file store.
    if let Some(api) = s.host.mcp_oauth_api() {
        if let Err(err) = api.save_sealed_connector_secret(&key, req.value.as_bytes()) {
            let status = if err == goat2_contracts::McpOAuthErrorCode::StoreLocked {
                StatusCode::LOCKED
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            return Ok(error_json(
                &s,
                &headers,
                status,
                "vault_write_failed",
                err.message(),
            ));
        }
    } else {
        let Ok(store) = goat2_host_secrets::mcp_oauth_store::McpOAuthTokenStore::open(&s.data_dir)
        else {
            return Ok(error_json(
                &s,
                &headers,
                StatusCode::INTERNAL_SERVER_ERROR,
                "vault_unavailable",
                "Sealed secret store could not be opened.",
            ));
        };
        if let Err(err) = store.save_sealed_connector_secret(&key, req.value.as_bytes()) {
            let status = if err.kind() == "locked" {
                StatusCode::LOCKED
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            return Ok(error_json(
                &s,
                &headers,
                status,
                "vault_write_failed",
                &err.to_string(),
            ));
        }
    }
    // Register all 3 wire encodings of this secret for live redaction; replacing a slot drops and
    // zeroizes the previous LiveSecretGroup.
    if let Some(group) = goat2_secret_redaction::register_live_secret_variants(&req.value) {
        let mut live = s.live_secrets.lock().unwrap_or_else(|e| e.into_inner());
        live.insert(key, group);
    }
    let declarative = s
        .host
        .connectors_service()
        .and_then(|svc| svc.registry.get(&req.connector_id))
        .is_some_and(|rec| rec.tier == ConnectorTier::Tier2Declarative);
    if declarative {
        import::verify(&s, &req.connector_id).await;
    }
    // Strictly write-only: never echo `req.value` back.
    Ok(ok_json(
        &s,
        &headers,
        json!({ "stored": true, "connectorId": req.connector_id, "slotName": req.slot_name }),
    ))
}
