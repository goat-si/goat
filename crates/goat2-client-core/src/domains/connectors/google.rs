//! Consent before Google Workspace data goes to an AI model.
//!
//! The host classifies the plan and enforces the result. This module makes sure a missing, unknown or unproven answer
//! never reads as a looser rule than the personal plan one.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::types::{GoogleAiTransferFingerprint, GoogleAiTransferPolicy as Policy};
use super::wire::{CatalogEntry, Connector, is_true, string};

/// Longest reason code passed on.
const REASON_MAX_BYTES: usize = 64;

/// Catalog IDs of the Google Workspace apps, with the host each one talks to.
const GOOGLE_WORKSPACE: [(&str, &str); 6] = [
    ("gmail", "gmailmcp.googleapis.com"),
    ("google-calendar", "calendarmcp.googleapis.com"),
    ("google-drive", "drivemcp.googleapis.com"),
    ("google-docs", "docsmcp.googleapis.com"),
    ("google-sheets", "sheetsmcp.googleapis.com"),
    ("google-slides", "slidesmcp.googleapis.com"),
];

/// Whether an app reads Google Workspace data. A server a person added by address counts too.
pub(super) fn is_google_workspace(
    entry: Option<&CatalogEntry>,
    connector: Option<&Connector>,
) -> bool {
    let by_id = |id: &str| GOOGLE_WORKSPACE.iter().any(|(known, _)| *known == id);
    let by_host = |raw: &str| {
        url::Url::parse(raw).is_ok_and(|url| {
            let host = url.host_str().unwrap_or_default().trim_end_matches('.');
            GOOGLE_WORKSPACE.iter().any(|(_, known)| *known == host)
        })
    };
    entry.is_some_and(|entry| entry.google || by_id(&entry.id))
        || connector.is_some_and(|connector| {
            connector.preset_id.as_deref().is_some_and(by_id)
                || (connector.from_catalog && by_id(&connector.id))
                || connector.url.as_deref().is_some_and(by_host)
        })
}

/// What one Google Workspace app has to ask.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Transfer {
    pub policy: Policy,
    pub fingerprint: Option<GoogleAiTransferFingerprint>,
    pub provider_instance_id: Option<String>,
    pub reason: Option<String>,
    pub can_attest_paid_key: bool,
    pub paid_key_attested: bool,
}

impl Transfer {
    /// The rule for a host that says nothing usable.
    const fn unknown() -> Self {
        Self {
            policy: Policy::PersonalPlanConfirm,
            fingerprint: None,
            provider_instance_id: None,
            reason: None,
            can_attest_paid_key: false,
            paid_key_attested: false,
        }
    }

    pub const fn not_google() -> Self {
        let mut transfer = Self::unknown();
        transfer.policy = Policy::None;
        transfer
    }
}

/// The policy for the computer, and for bots that use another provider.
pub(super) struct Transfers {
    machine: Transfer,
    per_bot: BTreeMap<String, Transfer>,
}

impl Transfers {
    /// A bot without an entry of its own follows the computer.
    pub fn for_bot(&self, bot_id: Option<&str>) -> &Transfer {
        bot_id
            .and_then(|id| self.per_bot.get(id))
            .unwrap_or(&self.machine)
    }
}

pub(super) fn parse(root: &Map<String, Value>) -> Transfers {
    Transfers {
        machine: transfer(root.get("googleAiTransfer")),
        // An entry that cannot be read stays in the map. Following the computer instead could loosen the rule.
        per_bot: root
            .get("googleAiTransferPerBot")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .map(|(bot, state)| (bot.clone(), transfer(Some(state))))
            .collect(),
    }
}

fn transfer(state: Option<&Value>) -> Transfer {
    let Some(state) = state.and_then(Value::as_object) else {
        return Transfer::unknown();
    };
    let provider_id = string(state, "providerId");
    let plan_tier = string(state, "planTier");
    let plan_known = provider_id.is_some() && plan_tier.is_some();
    let policy = match string(state, "policy").as_deref() {
        Some("free_gemini_blocked") => Policy::FreeGeminiBlocked,
        Some("commercial_or_api_confirm") if plan_known => Policy::CommercialOrApiConfirm,
        Some("local_only") if plan_known => Policy::LocalOnly,
        _ => Policy::PersonalPlanConfirm,
    };
    let host_fingerprint = string(state, "fingerprint");
    Transfer {
        policy,
        fingerprint: (host_fingerprint.is_some() || plan_known).then(|| {
            GoogleAiTransferFingerprint {
                host_fingerprint,
                provider_id,
                account_id: string(state, "accountId"),
                plan_tier,
            }
        }),
        provider_instance_id: string(state, "providerInstanceId"),
        reason: string(state, "reason").filter(|reason| {
            reason.len() <= REASON_MAX_BYTES
                && reason
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        }),
        can_attest_paid_key: policy == Policy::FreeGeminiBlocked
            && is_true(state, "canAttestPaidGeminiKey"),
        paid_key_attested: is_true(state, "paidGeminiKeyAttested"),
    }
}
