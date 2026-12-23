//! Consent before Google Workspace data goes to an AI model.
//!
//! The host classifies the plan and enforces the result. This module makes sure a missing, unknown or unproven answer
//! never reads as a looser rule than the personal plan one.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::types::{
    GoogleAiTransferFingerprint, GoogleAiTransferPolicy as Policy, GoogleAiTransferState as State,
};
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

/// The rule for a host that says nothing usable.
const fn unknown() -> State {
    State {
        policy: Policy::PersonalPlanConfirm,
        fingerprint: None,
        provider_instance_id: None,
        reason: None,
        can_attest_paid_gemini_key: false,
        paid_gemini_key_attested: false,
    }
}

pub(super) const fn not_google() -> State {
    let mut state = unknown();
    state.policy = Policy::None;
    state
}

/// The rule for the computer, for bots that use another provider, and for providers outside a bot.
pub(super) struct Transfers {
    machine: State,
    per_bot: BTreeMap<String, State>,
    pub per_provider: BTreeMap<String, State>,
}

impl Transfers {
    /// A bot without an entry of its own follows the computer.
    pub fn for_bot(&self, bot_id: Option<&str>) -> &State {
        bot_id
            .and_then(|id| self.per_bot.get(id))
            .unwrap_or(&self.machine)
    }
}

pub(super) fn parse(root: &Map<String, Value>) -> Transfers {
    // An entry that cannot be read stays in its map. Following the computer instead could loosen the rule.
    let by_key = |key: &str| {
        root.get(key)
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .map(|(id, state)| (id.clone(), transfer(Some(state))))
            .collect()
    };
    Transfers {
        machine: transfer(root.get("googleAiTransfer")),
        per_bot: by_key("googleAiTransferPerBot"),
        per_provider: by_key("googleAiTransferPerProvider"),
    }
}

/// Without a snapshot nothing is known.
impl Default for Transfers {
    fn default() -> Self {
        parse(&Map::new())
    }
}

fn transfer(state: Option<&Value>) -> State {
    let Some(state) = state.and_then(Value::as_object) else {
        return unknown();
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
    State {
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
        can_attest_paid_gemini_key: policy == Policy::FreeGeminiBlocked
            && is_true(state, "canAttestPaidGeminiKey"),
        paid_gemini_key_attested: is_true(state, "paidGeminiKeyAttested"),
    }
}
