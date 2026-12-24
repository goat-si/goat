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
            GOOGLE_WORKSPACE.iter().any(|(_, known)| {
                host.strip_suffix(known)
                    .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
            })
        })
    };
    entry.is_some_and(|entry| entry.google || by_id(&entry.id))
        || connector.is_some_and(|connector| {
            connector.preset_id.as_deref().is_some_and(by_id)
                || (connector.from_catalog && by_id(&connector.id))
                || connector.url.as_deref().is_some_and(by_host)
        })
}

/// A rule without any details.
const fn plain(policy: Policy) -> State {
    State {
        policy,
        fingerprint: None,
        provider_instance_id: None,
        reason: None,
        can_attest_paid_gemini_key: false,
        paid_gemini_key_attested: false,
    }
}

pub(super) const fn not_google() -> State {
    plain(Policy::None)
}

/// The rule for the computer, for bots that use another provider, and for providers outside a bot.
pub(super) struct Transfers {
    machine: State,
    pub per_bot: BTreeMap<String, State>,
    /// The rule of the computer, or a stricter one when the host sent bot rules in a shape that cannot be read.
    pub unlisted_bot: State,
    pub per_provider: BTreeMap<String, State>,
    pub unlisted_provider: State,
}

impl Transfers {
    /// The rule for a bot, or for the computer when no bot is named.
    pub fn for_bot(&self, bot_id: Option<&str>) -> &State {
        bot_id.map_or(&self.machine, |id| {
            self.per_bot.get(id).unwrap_or(&self.unlisted_bot)
        })
    }
}

pub(super) fn parse(root: &Map<String, Value>) -> Transfers {
    let machine = transfer(root.get("googleAiTransfer"), Policy::PersonalPlanConfirm);
    // What an entry that cannot be read means. It must not be looser than the rule of the computer it runs on.
    let fallback = if machine.policy == Policy::FreeGeminiBlocked {
        Policy::FreeGeminiBlocked
    } else {
        Policy::PersonalPlanConfirm
    };
    let by_key = |key: &str| {
        root.get(key)
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .map(|(id, state)| (id.clone(), transfer(Some(state), fallback)))
            .collect()
    };
    let unreadable = |key: &str| {
        root.get(key)
            .filter(|map| !map.is_null() && !map.is_object())
            .map(|_| plain(fallback))
    };
    Transfers {
        per_bot: by_key("googleAiTransferPerBot"),
        unlisted_bot: unreadable("googleAiTransferPerBot").unwrap_or_else(|| machine.clone()),
        unlisted_provider: unreadable("googleAiTransferPerProvider")
            .unwrap_or_else(|| machine.clone()),
        machine,
        per_provider: by_key("googleAiTransferPerProvider"),
    }
}

/// Without a snapshot nothing is known.
impl Default for Transfers {
    fn default() -> Self {
        parse(&Map::new())
    }
}

/// Reads one rule. `fallback` is the policy when the host's own is missing, unknown or unproven.
fn transfer(state: Option<&Value>, fallback: Policy) -> State {
    let Some(state) = state.and_then(Value::as_object) else {
        return plain(fallback);
    };
    let provider_id = string(state, "providerId");
    let plan_tier = string(state, "planTier");
    let plan_known = provider_id.is_some() && plan_tier.is_some();
    let sent = string(state, "policy");
    let blocked_by_host = sent.as_deref() == Some("free_gemini_blocked");
    let policy = match sent.as_deref() {
        Some("free_gemini_blocked") => Policy::FreeGeminiBlocked,
        Some("personal_plan_confirm") => Policy::PersonalPlanConfirm,
        Some("commercial_or_api_confirm") if plan_known => Policy::CommercialOrApiConfirm,
        Some("local_only") if plan_known => Policy::LocalOnly,
        // A newer host can block for a reason this version does not know. A question would be looser than that.
        Some(unknown) if unknown.ends_with("_blocked") => Policy::FreeGeminiBlocked,
        _ => fallback,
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
        can_attest_paid_gemini_key: blocked_by_host && is_true(state, "canAttestPaidGeminiKey"),
        paid_gemini_key_attested: is_true(state, "paidGeminiKeyAttested"),
    }
}
