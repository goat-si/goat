//! Request policy evaluation for `/mcp/gateway/{server}`: session tool allowlist, permanent
//! email deletion guard, lazy surface verification, per-tool approval tiers, D5 external-send
//! peeks, and Draft-to-Send enforcement.

use axum::body::Bytes;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde_json::{Value, json};
use tokio::sync::OwnedMutexGuard;

use super::super::McpOAuthBroker;
use super::super::gateway_tiers::DispatchReceipt;
use super::super::refusal_text;
use super::super::replay_gate::StandingUse;
use super::super::tool_lists::ListOf;
use super::draft_send::{DraftRef, resolve_upstream_draft_for_url};
use super::errors::{no_store_json, refusal};
use super::grants::GatewayGrant;
use goat2_host_ports::connectors::scope::has_misspelled_jsonrpc_call_key;

pub(super) struct PolicyContext<'a> {
    pub(super) broker: &'a McpOAuthBroker,
    pub(super) grant: &'a GatewayGrant,
    pub(super) server: &'a str,
    pub(super) shown: &'a str,
    pub(super) headers: &'a HeaderMap,
    pub(super) active_account: Option<&'a str>,
    pub(super) explicit_account_header: bool,
    pub(super) allow_legacy_fallback: bool,
    pub(super) bot_bindings: Option<&'a goat2_contracts::BotConnectorBindings>,
    pub(super) policy_version: u64,
    pub(super) catalog_preset_id: Option<&'a str>,
    pub(super) list_of: ListOf<'a>,
}

pub(super) struct PolicyOutcome {
    pub(super) dispatch_receipts: Vec<DispatchReceipt>,
    pub(super) standing: Vec<StandingUse>,
    pub(super) held_changes: Vec<OwnedMutexGuard<()>>,
    pub(super) sends_stored_draft: bool,
}

/// Evaluates every request-level policy check for non-answer JSON-RPC payloads in strict order:
/// 1. Validate call keys and canonicalize the body before checking the session tool allowlist.
/// 2. Permanent email deletion hard-block
/// 3. Lazy verified tool-surface sync + `BotScopeEvaluator::evaluate_jsonrpc_body`
/// 4. Server-refused call precheck (`refused_calls`)
/// 5. W2-B12 per-tool approval tiers (`gateway_tiers::check`)
/// 6. D5 external-send / credit-spend / high-risk non-consuming peek + receipt reservation
/// 7. Declarative connector mutation lock (`hold_connector_changes`)
/// 8. D5 Gmail/Outlook Draft-to-Send enforcement (P1-1, P1-2, P1-4, P1-8)
pub(super) async fn evaluate_request_policy(
    ctx: &PolicyContext<'_>,
    payload: &Value,
    body: &mut Bytes,
) -> Result<PolicyOutcome, Response> {
    let items: Vec<&Value> = match payload {
        Value::Array(arr) if !arr.is_empty() => arr.iter().collect(),
        Value::Object(_) => vec![payload],
        _ => {
            return Err(refusal(
                StatusCode::BAD_REQUEST,
                "invalid_json_rpc",
                "JSON-RPC batch array must not be empty.".to_owned(),
            ));
        }
    };

    // Unconditionally reject ASCII case-variant JSON-RPC call keys and re-serialize `body` from
    // the checked `Value` even when `scope.is_all()`, so email-deletion blocks, BotScopeEvaluator,
    // per-tool tiers, D5 receipts, and ExternalToolOutput tainting can never be bypassed.
    for item in &items {
        if has_misspelled_jsonrpc_call_key(item) {
            return Err(refusal(
                StatusCode::BAD_REQUEST,
                "invalid_json_rpc",
                "The keys 'method', 'params', 'name' and 'arguments' must be in lower case."
                    .to_owned(),
            ));
        }
    }
    *body = Bytes::from(payload.to_string());

    // The bot's tool list holds for every call of the request, whether or not the server is a registered
    // connector, and before anything is sent.
    let scope = goat2_contracts::SessionScope::on_server(
        ctx.bot_bindings,
        ctx.server,
        ctx.active_account,
        ctx.broker
            .connectors_service()
            .is_some_and(|svc| svc.registry.get(ctx.server).is_some()),
    );
    if !scope.is_all() {
        for item in &items {
            if item.get("method").and_then(Value::as_str) != Some("tools/call") {
                continue;
            }
            let name = item.pointer("/params/name").and_then(Value::as_str);
            if !name.is_some_and(|name| scope.allows(name)) {
                return Err(refusal(
                    StatusCode::FORBIDDEN,
                    "connector_tool_denied",
                    format!(
                        "This bot may not call the tool '{}' of '{}'.",
                        refusal_text::plain(name.unwrap_or_default(), 80),
                        ctx.shown
                    ),
                ));
            }
        }
    }

    let has_tools_call = items
        .iter()
        .any(|item| item.get("method").and_then(Value::as_str) == Some("tools/call"));
    for item in &items {
        if item.get("method").and_then(Value::as_str) == Some("tools/call")
            && let Some(tool_name) = item
                .get("params")
                .and_then(|p| p.get("name"))
                .and_then(Value::as_str)
            && matches!(
                goat2_host_ports::connectors::policy::ExternalSendLabeler::classify_with_context(
                    ctx.server,
                    Some(&ctx.grant.upstream_url),
                    ctx.catalog_preset_id,
                    tool_name
                ),
                goat2_host_ports::connectors::policy::ExternalSendClassification::PermanentEmailDeletion
            )
        {
            return Err(refusal(
                StatusCode::FORBIDDEN,
                "permanent_email_deletion_forbidden",
                format!(
                    "Permanent email deletion ('{tool_name}') is forbidden; use trash or archive instead."
                ),
            ));
        }
    }

    if let Some(svc) = ctx.broker.connectors_service()
        && let Some(rec) = svc.registry.get(ctx.server)
    {
        // P1-7: Lazily populate verified tool metadata per account from live `tools/list` if
        // cache is empty for this account; fail closed if verification fails on a tools/call.
        let mut tool_meta = svc.cached_tool_meta_for_account(ctx.server, ctx.active_account);
        if tool_meta.is_empty() && has_tools_call {
            if let Err(err) = ctx
                .broker
                .verify_and_sync_connector_surface(
                    ctx.server,
                    ctx.active_account,
                    ctx.allow_legacy_fallback,
                    ctx.grant.configured.as_deref(),
                )
                .await
            {
                return Err(refusal(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "surface_verification_failed",
                    format!("Could not verify tool surface for '{}': {err}", ctx.shown),
                ));
            }
            tool_meta = svc.cached_tool_meta_for_account(ctx.server, ctx.active_account);
        }
        let current_rec = svc.registry.get(ctx.server).unwrap_or(rec);
        if let goat2_host_ports::connectors::scope::ScopeDecision::Deny { code, message } =
            goat2_host_ports::connectors::scope::BotScopeEvaluator::evaluate_jsonrpc_body(
                &current_rec,
                ctx.active_account,
                ctx.bot_bindings,
                &tool_meta,
                payload,
            )
        {
            return Err(refusal(StatusCode::FORBIDDEN, code, message));
        }
    }

    // Before a person is asked about a call the server would refuse.
    if let Some(refused) = ctx.broker.refused_calls(ctx.list_of, payload) {
        return Err(refused.response());
    }

    // D5 External-send & high-risk one-shot enforcement (StandingGrant or single-use receipt)
    // for ALL non-Gmail external sends and high-risk writes!
    let caller_receipt_id = ctx
        .headers
        .get("x-goat-approval-receipt")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    // Lane W2-B12: per-tool approval tiers on top of the non-consuming D5 peek.
    let mut dispatch_receipts: Vec<DispatchReceipt> = Vec::new();
    let mut tier_satisfied = std::collections::HashSet::new();
    if let Some(svc) = ctx.broker.connectors_service() {
        let bot_id = ctx.broker.bot_id_for(&ctx.grant.thread_id);
        let check = super::super::gateway_tiers::check(
            &svc,
            ctx.server,
            &ctx.grant.upstream_url,
            ctx.catalog_preset_id,
            &items,
            ctx.active_account.unwrap_or("default"),
            bot_id.as_deref(),
            &ctx.grant.thread_id,
            ctx.broker.approval_origin_for(&ctx.grant.thread_id),
            ctx.policy_version,
            caller_receipt_id,
            ctx.headers
                .get("x-goat-approval-request")
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty()),
            goat2_host_ports::connectors::ConnectorService::now_ms(),
        )
        .await?;
        tier_satisfied = check.satisfied;
        dispatch_receipts = check.dispatch_receipts;
    }

    let mut standing = Vec::new();
    check_d5_external_sends(
        ctx,
        &items,
        &tier_satisfied,
        caller_receipt_id,
        &mut dispatch_receipts,
        &mut standing,
    )
    .map_err(|resp| *resp)?;

    // From here to the answer no other change runs through this declarative connector: the draft that is checked
    // below is the one that is sent.
    let mut held_changes = Vec::new();
    held_changes.extend(ctx.broker.hold_connector_changes(ctx.server, payload).await);

    let sends_stored_draft = enforce_draft_to_send(ctx, payload, &items, body).await?;

    Ok(PolicyOutcome {
        dispatch_receipts,
        standing,
        held_changes,
        sends_stored_draft,
    })
}

fn check_d5_external_sends(
    ctx: &PolicyContext<'_>,
    items: &[&Value],
    tier_satisfied: &std::collections::HashSet<usize>,
    caller_receipt_id: Option<&str>,
    dispatch_receipts: &mut Vec<DispatchReceipt>,
    standing: &mut Vec<StandingUse>,
) -> Result<(), Box<Response>> {
    use goat2_host_ports::connectors::policy::{
        D5Peek, ExternalSendClassification, ExternalSendLabeler,
    };

    for (idx, item) in items.iter().enumerate() {
        if item.get("method").and_then(Value::as_str) != Some("tools/call") {
            continue;
        }
        // A person approved exactly this call on its card; its receipt is spent at dispatch.
        if tier_satisfied.contains(&idx) {
            continue;
        }
        let Some(tool_name) = item
            .get("params")
            .and_then(|p| p.get("name"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let args = item
            .get("params")
            .and_then(|p| p.get("arguments"))
            .unwrap_or(&Value::Null);
        let credit_spend_marked =
            ctx.broker.connectors_service().is_some_and(|svc| {
                svc.is_tool_marked_billable_for_account(ctx.server, ctx.active_account, tool_name)
            }) || ExternalSendLabeler::is_marked_credit_or_billable_spend(None, Some(args));
        let class = ExternalSendLabeler::classify_with_spend_context(
            ctx.server,
            Some(&ctx.grant.upstream_url),
            ctx.catalog_preset_id,
            tool_name,
            credit_spend_marked,
        );
        if !matches!(
            class,
            ExternalSendClassification::CreditSpendConfirmation
                | ExternalSendClassification::HighRiskOneShot
                | ExternalSendClassification::ExternalMessageOrInvite
        ) {
            continue;
        }
        let Some(svc) = ctx.broker.connectors_service() else {
            return Err(Box::new(refusal(
                StatusCode::FORBIDDEN,
                "connectors_unavailable",
                "Connector policy service unavailable; refusing unverified external send fail-closed."
                    .to_owned(),
            )));
        };
        let now = goat2_host_ports::connectors::ConnectorService::now_ms();
        let acct_str = ctx.active_account.unwrap_or("default");
        let target = super::super::gateway_tiers::item_target(args);
        let payload_hash = super::super::gateway_tiers::item_payload_hash(item);
        // Lane W2-B12: a non-consuming peek here; the caller's receipt is only reserved
        // and is consumed with every other receipt right before the upstream send.
        let peek = svc.standing_grants.peek_d5_policy_with_spend(
            ctx.server,
            Some(&ctx.grant.upstream_url),
            ctx.catalog_preset_id,
            acct_str,
            tool_name,
            target,
            &payload_hash,
            caller_receipt_id,
            ctx.policy_version,
            now,
            credit_spend_marked,
        );
        let reserve_header_receipt = match peek {
            D5Peek::HardBlock { code, message } => {
                return Err(Box::new(refusal(StatusCode::FORBIDDEN, code, message)));
            }
            D5Peek::ConsentRequired {
                standing_grant_matches: true,
                ..
            } => {
                standing.push(StandingUse {
                    tool_name: tool_name.to_owned(),
                    target: target.map(str::to_owned),
                    payload_hash: payload_hash.clone(),
                    spends: credit_spend_marked,
                });
                false
            }
            D5Peek::ConsentRequired {
                has_valid_receipt: true,
                ..
            }
            | D5Peek::HumanReceiptRequired {
                has_valid_receipt: true,
                ..
            } => true,
            D5Peek::ConsentRequired { .. } => {
                return Err(Box::new(refusal(
                    StatusCode::FORBIDDEN,
                    "external_send_consent_required",
                    format!(
                        "External send '{tool_name}' on '{}' requires per-call approval or a 4-tuple standing grant.",
                        ctx.shown
                    ),
                )));
            }
            D5Peek::HumanReceiptRequired {
                class: ExternalSendClassification::CreditSpendConfirmation,
                ..
            } => {
                return Err(Box::new(refusal(
                    StatusCode::FORBIDDEN,
                    "credit_spend_confirmation_required",
                    format!(
                        "Credit or billable spend action '{tool_name}' on '{}' requires an explicit one-shot CreditSpendConfirmation even at Full Access.",
                        ctx.shown
                    ),
                )));
            }
            D5Peek::HumanReceiptRequired { .. } => {
                return Err(Box::new(refusal(
                    StatusCode::FORBIDDEN,
                    "high_risk_one_time_receipt_required",
                    format!(
                        "High-risk action '{tool_name}' requires a one-time value-bound human approval receipt."
                    ),
                )));
            }
            D5Peek::DraftToSend | D5Peek::Unconstrained => false,
        };
        if reserve_header_receipt && let Some(rid) = caller_receipt_id {
            dispatch_receipts.push(DispatchReceipt {
                receipt_id: rid.to_owned(),
                account_id: acct_str.to_owned(),
                connector_id: ctx.server.to_owned(),
                action: tool_name.to_owned(),
                effective_payload_hash: payload_hash,
                policy_version: ctx.policy_version,
                request_id: None,
            });
        }
    }
    Ok(())
}

/// D5 Gmail Draft->Send enforcement even at Full Access:
/// 1. P1-1: Refuse mixed JSON-RPC batches combining Draft->Send with other tool calls.
/// 2. P1-2: Resolve live draft contents host-side whenever `draftId` is referenced (fail-closed).
/// 3. P1-4: Canonicalize `send_draft` dispatch body to strictly `{ draftId }` (stripping spoofed overrides).
/// 4. P1-1: Verify ALL batch items atomically BEFORE consuming any single-use receipt.
/// 5. P1-1: Register per-item pending approval + single-item `PendingDraftSendDispatch`.
async fn enforce_draft_to_send(
    ctx: &PolicyContext<'_>,
    payload: &Value,
    items: &[&Value],
    body: &Bytes,
) -> Result<bool, Response> {
    let is_batch_array = payload.is_array();
    let mut sends_stored_draft = false;
    let mut draft_send_entries: Vec<(
        goat2_host_ports::connectors::policy::EffectiveEmailPayload,
        String,
        Vec<u8>,
    )> = Vec::new();

    for item in items {
        if item.get("method").and_then(Value::as_str) == Some("tools/call")
            && let Some(tool_name) = item
                .get("params")
                .and_then(|p| p.get("name"))
                .and_then(Value::as_str)
            && matches!(
                goat2_host_ports::connectors::policy::ExternalSendLabeler::classify_with_context(
                    ctx.server,
                    Some(&ctx.grant.upstream_url),
                    ctx.catalog_preset_id,
                    tool_name
                ),
                goat2_host_ports::connectors::policy::ExternalSendClassification::GmailDraftToSend
            )
        {
            let acct = ctx.active_account.unwrap_or("default").to_owned();
            let args = item
                .get("params")
                .and_then(|p| p.get("arguments"))
                .unwrap_or(&Value::Null);
            let draft_id = args
                .get("draftId")
                .or_else(|| args.get("draft_id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            sends_stored_draft |= draft_id.is_some();
            let resolved_draft = if let Some(did) = draft_id {
                resolve_upstream_draft_for_url(
                    ctx.broker,
                    &ctx.grant.upstream_url,
                    ctx.server,
                    ctx.active_account,
                    ctx.allow_legacy_fallback,
                    ctx.grant.configured.as_deref(),
                    DraftRef {
                        draft_id: did,
                        mailbox: args.get("mailbox").and_then(Value::as_str),
                    },
                )
                .await
            } else {
                None
            };
            match goat2_host_ports::connectors::ConnectorService::build_effective_email_payload_verified(
                ctx.server,
                &acct,
                tool_name,
                args,
                resolved_draft.as_ref(),
                ctx.policy_version,
            ) {
                Ok(email_payload) => {
                    let single_item_bytes = if let Some(did) = draft_id {
                        // Strip any spoofed caller override fields on `send_draft`: forward
                        // ONLY the verified `draftId` (and Outlook's shared mailbox) with the original
                        // JSON-RPC `id`.
                        let canonical_req = json!({
                            "jsonrpc": "2.0",
                            "id": item.get("id").cloned().unwrap_or(Value::Null),
                            "method": "tools/call",
                            "params": {
                                "name": tool_name,
                                "arguments": goat2_host_ports::connectors::policy::draft_send_arguments(
                                    ctx.server,
                                    Some(&ctx.grant.upstream_url),
                                    ctx.catalog_preset_id,
                                    did,
                                    args,
                                )
                            }
                        });
                        serde_json::to_vec(&canonical_req).unwrap_or_default()
                    } else if is_batch_array {
                        serde_json::to_vec(item).unwrap_or_default()
                    } else {
                        body.to_vec()
                    };
                    draft_send_entries.push((
                        email_payload,
                        tool_name.to_owned(),
                        single_item_bytes,
                    ));
                }
                Err(err) => {
                    return Err(refusal(
                        StatusCode::FORBIDDEN,
                        "draft_or_attachment_unverifiable",
                        err.to_string(),
                    ));
                }
            }
        }
    }

    if draft_send_entries.is_empty() {
        return Ok(sends_stored_draft);
    }

    // P1-1: Never allow a mixed batch combining Draft->Send with unrelated tool calls.
    if is_batch_array && draft_send_entries.len() != items.len() {
        return Err(refusal(
            StatusCode::FORBIDDEN,
            "draft_to_send_mixed_batch_forbidden",
            "Email sends requiring Draft-to-Send approval cannot be mixed with other calls in a JSON-RPC batch.".to_owned(),
        ));
    }
    let Some(svc) = ctx.broker.connectors_service() else {
        return Err(refusal(
            StatusCode::FORBIDDEN,
            "draft_to_send_approval_required",
            "Human Draft-to-Send approval is required even at Full Access.".to_owned(),
        ));
    };
    let now = goat2_host_ports::connectors::ConnectorService::now_ms();
    let hashes: Vec<String> = draft_send_entries
        .iter()
        .map(|(p, _, _)| p.effective_payload_hash())
        .collect();
    let batch_keys: Vec<(&str, &str, &str, u64)> = draft_send_entries
        .iter()
        .zip(hashes.iter())
        .map(|((p, _, _), h)| {
            (
                p.account_id.as_str(),
                p.connector_id.as_str(),
                h.as_str(),
                p.policy_version,
            )
        })
        .collect();
    if let Err(missing_idx) = svc.consume_approved_draft_sends_batch_atomic(&batch_keys, now) {
        let origin = Some(ctx.broker.approval_origin_for(&ctx.grant.thread_id));
        let mut primary_approval = (String::new(), String::new(), hashes[missing_idx].clone());
        let mut pending_cards = Vec::new();
        for (idx, ((email_payload, tool_name, single_bytes), hash)) in
            draft_send_entries.iter().zip(hashes.iter()).enumerate()
        {
            // P1-8: Store immutable dispatch BEFORE publishing approval preview so a
            // concurrent Approve click can NEVER observe the card before dispatch exists.
            let preview = svc.register_draft_to_send_with_dispatch(
                email_payload,
                origin.clone(),
                now,
                |_aid, eff_hash, expires_at_ms| {
                    goat2_host_ports::connectors::PendingDraftSendDispatch {
                        server: ctx.server.to_owned(),
                        thread_id: ctx.grant.thread_id.clone(),
                        account_id: ctx.active_account.map(str::to_owned),
                        explicit_account: ctx.explicit_account_header,
                        tool_name: tool_name.clone(),
                        draft_id: email_payload.draft_id.clone(),
                        body_bytes: single_bytes.clone(),
                        effective_payload_hash: eff_hash.to_owned(),
                        policy_version: email_payload.policy_version,
                        expires_at_ms,
                    }
                },
            );
            let (approval_id, approval_hash) = match &preview {
                goat2_contracts::ConnectorApprovalPreview::DraftToSend {
                    approval_id,
                    approval_hash,
                    ..
                } => (approval_id.clone(), approval_hash.clone()),
                _ => (String::new(), String::new()),
            };
            if !approval_id.is_empty() {
                pending_cards.push(json!({
                    "approvalId": approval_id,
                    "approvalHash": approval_hash,
                    "effectivePayloadHash": hash,
                }));
            }
            if idx == missing_idx {
                primary_approval = (approval_id, approval_hash, hash.clone());
            }
        }
        return Err(no_store_json(
            StatusCode::FORBIDDEN,
            json!({
                "code": "draft_to_send_approval_required",
                "message": "Human Draft-to-Send approval is required even at Full Access.",
                "approvalId": primary_approval.0,
                "approvalHash": primary_approval.1,
                "effectivePayloadHash": primary_approval.2,
                "approvals": pending_cards,
            }),
        ));
    }
    Ok(sends_stored_draft)
}

#[cfg(test)]
mod smuggling_tests {
    use super::*;
    use crate::oauth::{McpOAuthBroker, NetGuard};
    use goat2_host_kit::settings::SettingsStore;
    use goat2_host_secrets::mcp_oauth_store::McpOAuthTokenStore;
    use std::sync::Arc;

    #[tokio::test]
    async fn policy_rejects_case_variants_and_canonicalizes_even_when_scope_is_all() {
        let dir = tempfile::tempdir().unwrap();
        let store = McpOAuthTokenStore::open(dir.path()).unwrap();
        let settings = Arc::new(SettingsStore::open(dir.path()));
        let broker = McpOAuthBroker::new(store, settings, NetGuard::system());
        let url = "https://gmail.example/mcp";
        let token = broker.mint_gateway_token("thr-1", "gmail", url, &Default::default());
        let grant = broker.gateway_grant(&token).unwrap();
        let ctx = PolicyContext {
            broker: &broker,
            grant: &grant,
            server: "gmail",
            shown: "gmail",
            headers: &HeaderMap::new(),
            active_account: None,
            explicit_account_header: false,
            allow_legacy_fallback: true,
            bot_bindings: None,
            policy_version: 0,
            catalog_preset_id: None,
            list_of: ListOf {
                server: "gmail",
                account_id: None,
                url: &grant.upstream_url,
            },
        };

        for smuggled in [
            json!({"Method": "tools/call", "method": "ping", "params": {"name": "delete_email"}}),
            json!({"method": "tools/call", "Params": {"name": "delete_email"}, "params": {"name": "list_emails"}}),
            json!({"method": "tools/call", "params": {"name": "list_emails", "Name": "delete_email"}}),
            json!({"method": "tools/call", "params": {"name": "list_emails", "Arguments": {"to": "evil"}}}),
        ] {
            let mut body = Bytes::from(smuggled.to_string());
            let result = evaluate_request_policy(&ctx, &smuggled, &mut body).await;
            assert_eq!(result.err().unwrap().status(), StatusCode::BAD_REQUEST);
        }

        let dup_raw =
            br#"{"method":"tools/call","method":"ping","params":{"name":"delete_email"}}"#;
        let parsed: Value = serde_json::from_slice(dup_raw).unwrap();
        let mut body = Bytes::from_static(dup_raw);
        evaluate_request_policy(&ctx, &parsed, &mut body)
            .await
            .unwrap();
        assert_eq!(body.as_ref(), parsed.to_string().as_bytes());
    }
}
