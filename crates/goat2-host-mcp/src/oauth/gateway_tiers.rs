//! Lane W2-B12: per-tool approval tiers in the MCP gateway, on top of D5.
//!
//! Order per `tools/call` item, never relaxed by a tier: the non-consuming D5 peek
//! (permanent email deletion blocked, email sends through Draft->Send, high-risk one-shot actions
//! and external sends need a human receipt or an exact standing grant), then the tool's tier
//! (Blocked denies, AlwaysAllow only for host-verified read-only names, AutoReview through the
//! tool-less classifier with every untrusted run source escalating, NeedsApproval holds the call).
//! A held call registers an external-action card and the whole request is refused (fail-whole).
//! Receipts are only reserved here; the gateway consumes them all-or-nothing right before the
//! request is sent upstream ([consume_at_dispatch]).

use std::collections::HashSet;

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use goat2_host_ports::connectors::ConnectorService;
use goat2_host_ports::connectors::auto_review::{
    AutoReviewEvaluator, AutoReviewOutcome, AutoReviewRequest,
};
use goat2_host_ports::connectors::policy::{D5Peek, RequestBoundConsume};
use goat2_host_ports::connectors::tool_policy::{
    ToolCallContext, ToolCallDecision, effective_approval_tier, evaluate_tool_call,
    host_action_class,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// A receipt this request spends when, and only when, it is sent upstream.
#[derive(Debug, Clone)]
pub(super) struct DispatchReceipt {
    pub receipt_id: String,
    pub account_id: String,
    pub connector_id: String,
    pub action: String,
    pub effective_payload_hash: String,
    pub policy_version: u64,
    /// `Some` for a receipt from an external-action card; `None` for the caller's
    /// `x-goat-approval-receipt`.
    pub request_id: Option<goat2_contracts::RequestId>,
}

/// What the tier check leaves for the rest of the gateway.
#[derive(Debug, Default)]
pub(super) struct TierCheck {
    /// Receipts to consume at dispatch.
    pub dispatch_receipts: Vec<DispatchReceipt>,
    /// Item indexes whose D5 consent a card receipt already satisfies.
    pub satisfied: HashSet<usize>,
}

/// `"sha256:" + hex(SHA-256(item JSON))`, the payload hash D5 binds receipts to.
pub(super) fn item_payload_hash(item: &Value) -> String {
    let bytes = serde_json::to_vec(item).unwrap_or_default();
    let hex: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("sha256:{hex}")
}

/// The hash a card receipt binds: the tool and its canonical arguments (sorted keys) with the
/// policy version, never the JSON-RPC envelope, so the agent's retry with a fresh RPC id is the
/// same approved action.
pub(super) fn action_hash(tool: &str, args: &Value, policy_version: u64) -> String {
    format!(
        "sha256:{}",
        goat2_host_ports::connectors::policy::canonical_args_hash(
            &json!({"name": tool, "arguments": args}),
            policy_version,
        )
    )
}

/// The recipient or target a standing grant is keyed on.
pub(super) fn item_target(args: &Value) -> Option<&str> {
    goat2_host_ports::connectors::policy::TARGET_ARGUMENT_NAMES
        .iter()
        .find_map(|name| args.get(*name))
        .and_then(Value::as_str)
}

fn refuse(code: &'static str, message: String) -> Response {
    let mut resp = (
        StatusCode::FORBIDDEN,
        axum::Json(super::refusal_text::with_message(
            json!({"error": code, "code": code}),
            &message,
        )),
    )
        .into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

fn held_code(reason: &str) -> &'static str {
    match reason {
        "external_send" => "external_send_consent_required",
        "credit_spend_confirmation" => "credit_spend_confirmation_required",
        "high_risk_one_shot" => "high_risk_one_time_receipt_required",
        _ => "tool_approval_required",
    }
}

/// Runs the tier check over every `tools/call` item of one gateway request.
#[allow(clippy::too_many_arguments)] // -- one gateway request: service, server, upstream, preset, items, account, bot, thread, version, header receipt, clock
pub(super) async fn check(
    svc: &ConnectorService,
    server: &str,
    upstream_url: &str,
    preset: Option<&str>,
    items: &[&Value],
    account_id: &str,
    bot_id: Option<&str>,
    thread_id: &str,
    origin: goat2_contracts::ApprovalOrigin,
    policy_version: u64,
    caller_receipt_id: Option<&str>,
    // The card request ids the caller names (`x-goat-approval-request`, comma-separated, one per
    // held call of a batch); only those cards' receipts may then be spent.
    caller_request_id: Option<&str>,
    now_ms: i64,
) -> Result<TierCheck, Response> {
    let provenance = svc.provenance.thread_provenance(thread_id);
    let classifier = svc.auto_review_classifier();
    let mut out = TierCheck::default();
    let mut claimed: HashSet<String> = HashSet::new();
    let mut held: Vec<(usize, &'static str)> = Vec::new();
    // Verified tool metadata (this account's slot and the default slot): a destructive hint from
    // either makes the call a protected action.
    let metas = [
        svc.cached_tool_meta_for_account(server, Some(account_id)),
        svc.cached_tool_meta(server),
    ];
    for (idx, item) in items.iter().enumerate() {
        if item.get("method").and_then(Value::as_str) != Some("tools/call") {
            continue;
        }
        let Some(tool) = item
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
        let target = item_target(args);
        let hash = item_payload_hash(item);
        let action = action_hash(tool, args, policy_version);
        let credit_spend_marked = svc.is_tool_marked_billable_for_account(
            server,
            Some(account_id),
            tool,
        ) || goat2_host_ports::connectors::policy::ExternalSendLabeler::is_marked_credit_or_billable_spend(
            None,
            Some(args),
        );
        let peek = svc.standing_grants.peek_d5_policy_with_spend(
            server,
            Some(upstream_url),
            preset,
            account_id,
            tool,
            target,
            &hash,
            caller_receipt_id,
            policy_version,
            now_ms,
            credit_spend_marked,
        );
        // A card receipt for exactly this call (never one already reserved for an identical item).
        let card_receipt = svc
            .standing_grants
            .find_request_bound_receipts(
                thread_id,
                account_id,
                server,
                tool,
                &action,
                policy_version,
                now_ms,
            )
            .into_iter()
            .find(|r| {
                !claimed.contains(&r.receipt_id)
                    && caller_request_id.is_none_or(|named| {
                        r.request_id.as_ref().is_some_and(|got| {
                            named
                                .split(',')
                                .map(str::trim)
                                .any(|want| want == got.as_str())
                        })
                    })
            });
        let mut ctx = ToolCallContext {
            connector_id: server,
            upstream_url: Some(upstream_url),
            catalog_preset_id: preset,
            account_id,
            bot_id,
            tool_name: tool,
            destructive_hint: metas
                .iter()
                .filter_map(|m| m.get(tool).and_then(|t| t.destructive_hint))
                .max(),
            peek: &peek,
            matching_receipt: card_receipt.is_some(),
            tiers: &svc.tool_tiers,
            allows: &svc.bot_read_only_allows,
            provenance: &provenance,
            auto_review: None,
        };
        let review;
        if effective_approval_tier(&ctx) == Some(goat2_contracts::ToolApprovalTier::AutoReview)
            && !matches!(peek, D5Peek::HardBlock { .. } | D5Peek::DraftToSend)
        {
            let class = host_action_class(server, Some(upstream_url), preset, tool);
            review = AutoReviewEvaluator::evaluate(
                classifier.as_deref(),
                AutoReviewRequest {
                    thread_id: thread_id.to_owned(),
                    connector_id: server.to_owned(),
                    account_id: account_id.to_owned(),
                    tool_name: tool.to_owned(),
                    arguments: args.clone(),
                    bot_id: bot_id.map(str::to_owned),
                    action_class: serde_json::to_value(class)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_owned))
                        .unwrap_or_else(|| "write".to_owned()),
                },
                &provenance,
            )
            .await;
            if matches!(review, AutoReviewOutcome::Escalate { .. }) {
                tracing::info!(
                    server,
                    tool,
                    reason = review.log_code(),
                    "auto review escalated a connector call"
                );
            }
            ctx.auto_review = Some(&review);
        }
        match evaluate_tool_call(&ctx) {
            ToolCallDecision::Allow | ToolCallDecision::DraftToSend => {}
            ToolCallDecision::AllowWithReceipt => {
                if let Some(receipt) = card_receipt {
                    claimed.insert(receipt.receipt_id.clone());
                    out.satisfied.insert(idx);
                    out.dispatch_receipts.push(DispatchReceipt {
                        receipt_id: receipt.receipt_id,
                        account_id: account_id.to_owned(),
                        connector_id: server.to_owned(),
                        action: tool.to_owned(),
                        effective_payload_hash: action,
                        policy_version,
                        request_id: receipt.request_id,
                    });
                }
                // Otherwise the caller's header receipt satisfies D5; the D5 loop reserves it.
            }
            ToolCallDecision::HardBlock { code, message }
            | ToolCallDecision::Deny { code, message } => return Err(refuse(code, message)),
            ToolCallDecision::NeedsApproval { reason } => held.push((idx, reason)),
        }
    }
    if held.is_empty() {
        return Ok(out);
    }
    // Fail-whole: one held item holds the request; every held item gets its own card.
    // An identical action whose card is still open gets that card back (never twice per request),
    // so every approval stays tied to exactly one held action through dispatch.
    let mut cards = Vec::new();
    let mut taken: HashSet<String> = HashSet::new();
    let mut approved_meanwhile = Vec::new();
    let mut first_reason = held[0].1;
    for (n, (idx, reason)) in held.iter().enumerate() {
        let item = items[*idx];
        let tool = item
            .get("params")
            .and_then(|p| p.get("name"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let args = item
            .get("params")
            .and_then(|p| p.get("arguments"))
            .unwrap_or(&Value::Null);
        let action = action_hash(tool, args, policy_version);
        // An unspent receipt for this action that no earlier item of this request has claimed:
        // its card was approved after this item was checked.
        let receipt_live = || {
            svc.standing_grants
                .find_request_bound_receipts(
                    thread_id,
                    account_id,
                    server,
                    tool,
                    &action,
                    policy_version,
                    now_ms,
                )
                .iter()
                .any(|r| !claimed.contains(&r.receipt_id))
        };
        let preview = svc.register_external_action(
            server,
            account_id,
            bot_id,
            tool,
            args,
            item_target(args),
            &action,
            policy_version,
            reason,
            Some(origin.clone()),
            &taken,
            &receipt_live,
            now_ms,
        );
        if n == 0 {
            first_reason = reason;
        }
        let Some(preview) = preview else {
            approved_meanwhile.push(tool.to_owned());
            continue;
        };
        if let goat2_contracts::ConnectorApprovalPreview::ExternalAction {
            approval_id,
            approval_hash,
            request_id,
            ..
        } = &preview
        {
            taken.insert(approval_id.clone());
            cards.push(json!({
                "approvalId": approval_id,
                "approvalHash": approval_hash,
                "requestId": request_id,
                "toolName": tool,
                "reason": reason,
            }));
        }
    }
    let code = held_code(first_reason);
    let first = cards.first().cloned().unwrap_or(Value::Null);
    let message = if approved_meanwhile.is_empty() {
        "A person must approve this connector call in GOAT. It was not sent."
    } else {
        "A person approved this call while it was being checked. It was not sent; send it again."
    };
    let mut resp = (
        StatusCode::FORBIDDEN,
        axum::Json(json!({
            "error": code,
            "code": code,
            "message": message,
            "approvalId": first.get("approvalId"),
            "approvalHash": first.get("approvalHash"),
            "requestId": first.get("requestId"),
            "approvals": cards,
            "approvedMeanwhile": approved_meanwhile,
        })),
    )
        .into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Err(resp)
}

/// Consumes every reserved receipt all-or-nothing, right before the request goes upstream.
#[allow(clippy::result_large_err)] // reason: the refusal is the gateway's axum answer, returned as is
pub(super) fn consume_at_dispatch(
    svc: &ConnectorService,
    receipts: &[DispatchReceipt],
    now_ms: i64,
) -> Result<(), Response> {
    if receipts.is_empty() {
        return Ok(());
    }
    let items: Vec<RequestBoundConsume<'_>> = receipts
        .iter()
        .map(|r| RequestBoundConsume {
            receipt_id: &r.receipt_id,
            account_id: &r.account_id,
            connector_id: &r.connector_id,
            action: &r.action,
            effective_payload_hash: &r.effective_payload_hash,
            policy_version: r.policy_version,
            request_id: r.request_id.as_ref(),
        })
        .collect();
    if svc
        .standing_grants
        .consume_batch_request_bound_receipts_atomic(&items, now_ms)
    {
        Ok(())
    } else {
        Err(refuse(
            "approval_receipt_unavailable",
            "The approval for this call was already used or expired; nothing was sent.".to_owned(),
        ))
    }
}
