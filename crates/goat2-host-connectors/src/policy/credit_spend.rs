//! Mandatory one-shot `CreditSpendConfirmation` guard for credit-spending and billable
//! connected-app actions, enforced even when the thread runs in `FullAccess` mode.

use serde_json::Value;

use super::{
    D5Peek, D5PolicyDecision, ExternalSendClassification, ExternalSendLabeler, StandingGrantStore,
};

impl ExternalSendLabeler {
    /// Classifies `(connector_id, upstream_url, catalog_preset_id, tool_name)` with an explicit
    /// `credit_spend_or_billable` marker (from tool metadata/annotations/schema or call payload).
    ///
    /// Preserves `PermanentEmailDeletion` (hard block) and `GmailDraftToSend` (so draft
    /// resolution, canonicalization, and draft-bound receipts are never skipped); callers MUST
    /// also check [`Self::requires_credit_spend_confirmation`] to enforce mandatory one-shot
    /// `CreditSpendConfirmation` independently on billable Gmail/Outlook sends.
    pub fn classify_with_spend_context(
        connector_id: &str,
        upstream_url: Option<&str>,
        catalog_preset_id: Option<&str>,
        tool_name: &str,
        credit_spend_or_billable: bool,
    ) -> ExternalSendClassification {
        let base =
            Self::classify_with_context(connector_id, upstream_url, catalog_preset_id, tool_name);
        match base {
            ExternalSendClassification::PermanentEmailDeletion
            | ExternalSendClassification::GmailDraftToSend => base,
            _ if credit_spend_or_billable => ExternalSendClassification::CreditSpendConfirmation,
            other => other,
        }
    }

    /// Returns `true` when the action requires mandatory one-shot `CreditSpendConfirmation` even
    /// at `FullAccess`, independently of whether it also requires `GmailDraftToSend` handling.
    pub fn requires_credit_spend_confirmation(
        connector_id: &str,
        upstream_url: Option<&str>,
        catalog_preset_id: Option<&str>,
        tool_name: &str,
        credit_spend_or_billable: bool,
    ) -> bool {
        let base =
            Self::classify_with_context(connector_id, upstream_url, catalog_preset_id, tool_name);
        base != ExternalSendClassification::PermanentEmailDeletion
            && (credit_spend_or_billable
                || base == ExternalSendClassification::CreditSpendConfirmation)
    }

    /// Returns `true` when tool metadata annotations, tool descriptor (`_meta`, `meta`,
    /// `inputSchema` / `inputSchema.properties`), or call arguments mark the action as spending
    /// credits or incurring billable charges.
    pub fn is_marked_credit_or_billable_spend(
        annotations: Option<&Value>,
        arguments: Option<&Value>,
    ) -> bool {
        const BOOL_KEYS: &[&str] = &[
            "billable",
            "billableHint",
            "billableSpend",
            "billable_spend",
            "x-billable",
            "x_billable",
            "creditSpend",
            "credit_spend",
            "creditSpendHint",
            "x-credit-spend",
            "x_credit_spend",
            "requiresCreditSpendConfirmation",
            "requires_credit_spend_confirmation",
        ];
        const COST_KEYS: &[&str] = &[
            "creditCost",
            "credit_cost",
            "x-credit-cost",
            "x_credit_cost",
            "estimatedCreditCost",
            "estimated_credit_cost",
            "estimatedCredits",
            "estimated_credits",
            "billableCredits",
            "billable_credits",
        ];
        let is_positive_num = |v: &Value| -> bool {
            v.as_f64()
                .or_else(|| v.as_i64().map(|n| n as f64))
                .is_some_and(|n| n > 0.0)
        };
        let has_positive_flag = |obj: &serde_json::Map<String, Value>| -> bool {
            if BOOL_KEYS
                .iter()
                .any(|k| obj.get(*k).and_then(Value::as_bool) == Some(true))
            {
                return true;
            }
            COST_KEYS
                .iter()
                .any(|k| obj.get(*k).is_some_and(is_positive_num))
        };
        let has_meta_flag = |obj: &serde_json::Map<String, Value>| -> bool {
            has_positive_flag(obj)
                || ["_meta", "meta"].iter().any(|k| {
                    obj.get(*k)
                        .and_then(Value::as_object)
                        .is_some_and(has_positive_flag)
                })
        };
        let has_input_schema_flag = |schema: &serde_json::Map<String, Value>| -> bool {
            if has_meta_flag(schema) {
                return true;
            }
            let Some(props) = schema.get("properties").and_then(Value::as_object) else {
                return false;
            };
            props.iter().any(|(prop_name, prop_val)| {
                let Some(prop_obj) = prop_val.as_object() else {
                    return false;
                };
                if has_meta_flag(prop_obj) {
                    return true;
                }
                if BOOL_KEYS.contains(&prop_name.as_str())
                    && (prop_obj.get("const").and_then(Value::as_bool) == Some(true)
                        || prop_obj.get("default").and_then(Value::as_bool) == Some(true))
                {
                    return true;
                }
                if COST_KEYS.contains(&prop_name.as_str())
                    && (prop_obj.get("const").is_some_and(is_positive_num)
                        || prop_obj.get("default").is_some_and(is_positive_num)
                        || prop_obj.get("minimum").is_some_and(is_positive_num))
                {
                    return true;
                }
                false
            })
        };
        let inspect_value = |v: &Value| -> bool {
            let Some(obj) = v.as_object() else {
                return false;
            };
            has_meta_flag(obj)
                || obj
                    .get("inputSchema")
                    .or_else(|| obj.get("input_schema"))
                    .and_then(Value::as_object)
                    .is_some_and(has_input_schema_flag)
        };
        annotations.is_some_and(inspect_value) || arguments.is_some_and(inspect_value)
    }

    /// Returns `true` when `tool_name` names a credit-spending or billable connector action.
    /// Read-only balance/history lookups such as `get_credit_balance` or `list_credits` stay `false`.
    pub fn is_credit_or_billable_spend_name(tool_name: &str) -> bool {
        let tool = tool_name.to_ascii_lowercase();
        let words: Vec<&str> = tool
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        if words.is_empty() {
            return false;
        }
        let has_word = |needle: &str| words.contains(&needle);
        if has_word("billable") || tool.contains("billable_") || tool.contains("_billable") {
            return true;
        }
        let spend_verbs = [
            "spend", "consume", "deduct", "debit", "redeem", "purchase", "buy", "charge", "topup",
            "burn", "meter", "bill",
        ];
        let spend_nouns = ["credit", "credits", "balance", "quota", "usage"];
        let has_spend_verb = spend_verbs.iter().any(|v| has_word(v))
            || tool.contains("top_up")
            || (has_word("use") && (has_word("credit") || has_word("credits")));
        let has_spend_noun = spend_nouns.iter().any(|n| has_word(n));
        has_spend_verb && has_spend_noun
    }
}

impl StandingGrantStore {
    /// Like [`Self::peek_d5_policy`], additionally enforcing mandatory `CreditSpendConfirmation`
    /// whenever `credit_spend_or_billable` is `true` (from tool metadata or call payload).
    #[allow(clippy::too_many_arguments)] // -- connector, upstream, preset, account, tool, target, payload hash, receipt, policy version, clock, billable marker
    pub fn peek_d5_policy_with_spend(
        &self,
        connector_id: &str,
        upstream_url: Option<&str>,
        catalog_preset_id: Option<&str>,
        account_id: &str,
        tool_name: &str,
        recipient_or_target: Option<&str>,
        effective_payload_hash: &str,
        receipt_id: Option<&str>,
        policy_version: u64,
        now_ms: i64,
        credit_spend_or_billable: bool,
    ) -> D5Peek {
        let has_receipt = receipt_id.is_some_and(|rid| {
            self.has_valid_unconsumed_receipt(
                rid,
                account_id,
                connector_id,
                tool_name,
                effective_payload_hash,
                policy_version,
                now_ms,
            )
        });
        match ExternalSendLabeler::classify_with_spend_context(
            connector_id,
            upstream_url,
            catalog_preset_id,
            tool_name,
            credit_spend_or_billable,
        ) {
            ExternalSendClassification::PermanentEmailDeletion => D5Peek::HardBlock {
                code: "permanent_email_deletion_forbidden",
                message: format!(
                    "Permanent email deletion ({tool_name}) is forbidden; use trash or archive instead."
                ),
            },
            ExternalSendClassification::GmailDraftToSend if credit_spend_or_billable => {
                D5Peek::HumanReceiptRequired {
                    class: ExternalSendClassification::CreditSpendConfirmation,
                    has_valid_receipt: has_receipt,
                }
            }
            ExternalSendClassification::GmailDraftToSend => D5Peek::DraftToSend,
            ExternalSendClassification::CreditSpendConfirmation => D5Peek::HumanReceiptRequired {
                class: ExternalSendClassification::CreditSpendConfirmation,
                has_valid_receipt: has_receipt,
            },
            ExternalSendClassification::HighRiskOneShot => D5Peek::HumanReceiptRequired {
                class: ExternalSendClassification::HighRiskOneShot,
                has_valid_receipt: has_receipt,
            },
            ExternalSendClassification::ExternalMessageOrInvite => D5Peek::ConsentRequired {
                standing_grant_matches: recipient_or_target.is_some_and(|target| {
                    self.matches_standing_grant(account_id, connector_id, tool_name, target)
                }),
                has_valid_receipt: has_receipt,
            },
            ExternalSendClassification::None => D5Peek::Unconstrained,
        }
    }

    /// Like [`Self::evaluate_d5_call`], additionally enforcing mandatory one-shot
    /// `CreditSpendConfirmation` whenever `credit_spend_or_billable` is `true` even at `FullAccess`.
    #[allow(clippy::too_many_arguments)] // -- D5 evaluation binds connector, account, tool, target, hash, draft flags, receipt, clock, billable marker
    pub fn evaluate_d5_call_with_spend(
        &self,
        connector_id: &str,
        account_id: &str,
        tool_name: &str,
        recipient_or_target: Option<&str>,
        effective_payload_hash: &str,
        draft_id_present: bool,
        draft_content_resolved: bool,
        receipt_id: Option<&str>,
        policy_version: u64,
        now_ms: i64,
        credit_spend_or_billable: bool,
    ) -> D5PolicyDecision {
        match ExternalSendLabeler::classify_with_spend_context(
            connector_id,
            None,
            None,
            tool_name,
            credit_spend_or_billable,
        ) {
            ExternalSendClassification::PermanentEmailDeletion => D5PolicyDecision::HardBlock {
                code: "permanent_email_deletion_forbidden",
                message: format!(
                    "Permanent email deletion ('{tool_name}') is forbidden; use trash or archive instead."
                ),
            },
            ExternalSendClassification::GmailDraftToSend => {
                if draft_id_present && !draft_content_resolved {
                    return D5PolicyDecision::HardBlock {
                        code: "draft_content_unverified",
                        message: "Gmail draftId send requires resolving exact draft contents (To/Cc/Bcc/Subject/Body/Attachments) before approval."
                            .to_owned(),
                    };
                }
                if credit_spend_or_billable {
                    if let Some(rid) = receipt_id
                        && self.consume_receipt_atomic(
                            rid,
                            account_id,
                            connector_id,
                            "credit_spend_confirmation",
                            effective_payload_hash,
                            policy_version,
                            now_ms,
                        )
                    {
                        return D5PolicyDecision::Allow;
                    }
                    return D5PolicyDecision::RequireCreditSpendConfirmation {
                        code: "credit_spend_confirmation_required",
                        message: format!(
                            "Billable email send '{tool_name}' on '{connector_id}' requires an explicit one-shot CreditSpendConfirmation in addition to Draft->Send verification, even at Full Access."
                        ),
                        effective_payload_hash: effective_payload_hash.to_owned(),
                    };
                }
                if let Some(rid) = receipt_id
                    && self.consume_receipt_atomic(
                        rid,
                        account_id,
                        connector_id,
                        tool_name,
                        effective_payload_hash,
                        policy_version,
                        now_ms,
                    )
                {
                    return D5PolicyDecision::Allow;
                }
                D5PolicyDecision::RequireDraftToSendApproval {
                    code: "draft_to_send_approval_required",
                    message: format!(
                        "Gmail send '{tool_name}' requires an explicit Draft->Send human approval card even at Full Access."
                    ),
                    effective_payload_hash: effective_payload_hash.to_owned(),
                }
            }
            ExternalSendClassification::CreditSpendConfirmation => {
                if let Some(rid) = receipt_id
                    && self.consume_receipt_atomic(
                        rid,
                        account_id,
                        connector_id,
                        tool_name,
                        effective_payload_hash,
                        policy_version,
                        now_ms,
                    )
                {
                    return D5PolicyDecision::Allow;
                }
                D5PolicyDecision::RequireCreditSpendConfirmation {
                    code: "credit_spend_confirmation_required",
                    message: format!(
                        "Credit or billable spend action '{tool_name}' on '{connector_id}' requires an explicit one-shot CreditSpendConfirmation even at Full Access."
                    ),
                    effective_payload_hash: effective_payload_hash.to_owned(),
                }
            }
            ExternalSendClassification::HighRiskOneShot => {
                if let Some(rid) = receipt_id
                    && self.consume_receipt_atomic(
                        rid,
                        account_id,
                        connector_id,
                        tool_name,
                        effective_payload_hash,
                        policy_version,
                        now_ms,
                    )
                {
                    return D5PolicyDecision::Allow;
                }
                D5PolicyDecision::RequireConsent {
                    code: "high_risk_one_time_receipt_required",
                    message: format!(
                        "High-risk action '{tool_name}' requires a one-time value-bound human approval receipt."
                    ),
                }
            }
            ExternalSendClassification::ExternalMessageOrInvite => {
                if let Some(target) = recipient_or_target
                    && self.matches_standing_grant(account_id, connector_id, tool_name, target)
                {
                    return D5PolicyDecision::Allow;
                }
                if let Some(rid) = receipt_id
                    && self.consume_receipt_atomic(
                        rid,
                        account_id,
                        connector_id,
                        tool_name,
                        effective_payload_hash,
                        policy_version,
                        now_ms,
                    )
                {
                    return D5PolicyDecision::Allow;
                }
                D5PolicyDecision::RequireConsent {
                    code: "external_send_consent_required",
                    message: format!(
                        "External send '{tool_name}' on '{connector_id}' requires per-call approval or a 4-tuple standing grant."
                    ),
                }
            }
            ExternalSendClassification::None => D5PolicyDecision::Allow,
        }
    }
}
