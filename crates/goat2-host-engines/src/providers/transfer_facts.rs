//! What the Google Workspace AI-transfer policy needs to know about one provider instance: which
//! sign-in it uses, whether a Gemini key is in play and who the account is.
//!
//! The values here can be raw keys and emails. They stay in memory, are never logged, and leave this
//! module only to be turned into keyed digests by the host.

use std::collections::BTreeMap;

use goat2_contracts::{ProviderAuthSource, ProviderProbeResult, ServerProviderAuthStatus};

use super::instances::merged_config;
use super::{ProviderInstance, Providers, settings, usage, usage_account};

/// Variables that carry a Gemini API key.
pub const GEMINI_KEY_ENV: [&str; 3] = [
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "GOOGLE_GENERATIVE_AI_API_KEY",
];

/// Drivers that talk to one vendor, which is not Google.
const SINGLE_VENDOR: [&str; 5] = ["codex", "claudeAgent", "cursor", "grok", "muse"];

#[derive(Clone, PartialEq, Eq)]
pub enum GeminiKey {
    None,
    /// The exact key the instance uses.
    Exact(String),
    /// A Gemini key or API is in use, but not one this host can name exactly.
    Unreadable,
    NotRuledOut,
}

#[derive(Clone, PartialEq, Eq)]
pub struct TransferFacts {
    pub driver: String,
    /// The vendor behind a voice or media key. None for a provider instance.
    pub vendor: Option<String>,
    pub auth_kind: Option<String>,
    pub plan: Option<String>,
    pub custom_endpoint: bool,
    pub key_override: bool,
    pub gemini_key: GeminiKey,
    /// Names the account or credential. None when it cannot be identified, so nothing can be bound
    /// to it.
    pub identity: Option<Vec<String>>,
}

impl TransferFacts {
    /// The facts of one voice or media API key, sent only to `vendor`.
    pub fn of_key(driver: &str, vendor: &str, key: &str) -> Self {
        Self {
            driver: driver.to_owned(),
            vendor: Some(vendor.to_owned()),
            auth_kind: Some("api_key".to_owned()),
            plan: None,
            custom_endpoint: false,
            key_override: false,
            gemini_key: if vendor == "gemini" {
                GeminiKey::Exact(key.to_owned())
            } else {
                GeminiKey::None
            },
            identity: Some(vec!["key".to_owned(), key.to_owned()]),
        }
    }
}

/// Kinds only: the rest can hold a key or an email.
impl std::fmt::Debug for TransferFacts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let key = match self.gemini_key {
            GeminiKey::None => "none",
            GeminiKey::Exact(_) => "exact",
            GeminiKey::Unreadable => "unreadable",
            GeminiKey::NotRuledOut => "not ruled out",
        };
        f.debug_struct("TransferFacts")
            .field("driver", &self.driver)
            .field("gemini_key", &key)
            .field("identified", &self.identity.is_some())
            .finish_non_exhaustive()
    }
}

impl Providers {
    /// The transfer facts of a saved instance, from its settings and its last finished check.
    pub fn transfer_facts(&self, instance_id: &str) -> Option<TransferFacts> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let instance = state
            .instances
            .iter()
            .find(|i| i.instance_id == instance_id)?;
        Some(facts_of(
            instance,
            state.secrets.get(instance_id),
            state.probes.get(instance_id),
            usage::reported_account_id(&state, instance_id),
            |name| std::env::var(name).ok(),
        ))
    }
}

fn facts_of(
    instance: &ProviderInstance,
    secrets: Option<&BTreeMap<String, String>>,
    probe: Option<&ProviderProbeResult>,
    reported_account: Option<&str>,
    inherited: impl Fn(&str) -> Option<String>,
) -> TransferFacts {
    let driver = instance.driver.as_str();
    let auth = probe
        .map(|p| &p.auth)
        .filter(|a| a.status == ServerProviderAuthStatus::Authenticated);
    // The instance's own variables: a blank one hides the inherited one.
    let own = |name: &str| {
        instance
            .environment
            .iter()
            .any(|n| n == name)
            .then(|| secrets.and_then(|s| s.get(name)).cloned())
            .flatten()
    };

    if driver == "antigravity" {
        // The configured method, never the probe: a signed-out check omits it for OAuth.
        let config = merged_config(instance, secrets);
        let value = |key: &str| text(config.get(key).map(String::as_str));
        let method = value(settings::AUTH_METHOD).unwrap_or_else(|| "oauth-personal".to_owned());
        let keyed = matches!(method.as_str(), "gemini-api-key" | "agent-platform");
        let key = keyed.then(|| value(settings::API_KEY)).flatten();
        let own_key = GEMINI_KEY_ENV
            .iter()
            .any(|n| text(own(n).as_deref()).is_some());
        let gemini_key = match key {
            _ if own_key => GeminiKey::Unreadable,
            Some(key) => GeminiKey::Exact(key),
            None if method == "gemini-api-key" => GeminiKey::Unreadable,
            None => GeminiKey::None,
        };
        let identity = match &gemini_key {
            GeminiKey::Exact(key) => Some(vec!["key".to_owned(), key.clone()]),
            _ => auth.and_then(|a| text(a.email.as_deref())).map(|email| {
                let project = value(settings::GCP_PROJECT).unwrap_or_default();
                vec!["email".to_owned(), email.to_lowercase(), project]
            }),
        };
        return TransferFacts {
            driver: driver.to_owned(),
            vendor: None,
            auth_kind: Some(method),
            plan: None,
            custom_endpoint: false,
            key_override: false,
            gemini_key,
            identity,
        };
    }

    let single_vendor = SINGLE_VENDOR.contains(&driver);
    let key_in_env = GEMINI_KEY_ENV.iter().any(|name| {
        let own_value = own(name);
        // Single-vendor drivers drop inherited keys of other vendors before they start.
        let value = own_value.or_else(|| (!single_vendor).then(|| inherited(name)).flatten());
        text(value.as_deref()).is_some()
    });
    let lists_gemini = auth.and_then(|a| a.uses_gemini_api);
    let gemini_key = if key_in_env || lists_gemini == Some(true) {
        // The engine may prefer a key from its own files, so the one seen here is not proven to be
        // the one in use.
        GeminiKey::Unreadable
    } else if single_vendor || lists_gemini == Some(false) {
        GeminiKey::None
    } else {
        GeminiKey::NotRuledOut
    };

    let auth_kind = auth.and_then(|a| text(a.auth_type.as_deref()));
    let api_key_kind = auth_kind.as_deref().is_some_and(is_api_key_kind);
    let account = text(reported_account);
    let identity = auth.and_then(|a| {
        if usage_account::needs_account_id(driver) && !api_key_kind {
            // One email can hold several accounts, so wait for the account id.
            return account.clone().map(|id| vec!["account".to_owned(), id]);
        }
        let email = text(a.email.as_deref()).map(|e| e.to_lowercase());
        let workspace = text(a.workspace_id.as_deref());
        if api_key_kind {
            return Some(vec![
                "api-key".to_owned(),
                email.unwrap_or_default(),
                workspace.unwrap_or_default(),
            ]);
        }
        email.map(|email| vec!["email".to_owned(), email, workspace.unwrap_or_default()])
    });
    TransferFacts {
        driver: driver.to_owned(),
        vendor: None,
        plan: auth.and_then(|a| text(a.plan_tier.as_deref())),
        custom_endpoint: auth.is_some_and(|a| a.endpoint.is_some())
            || instance.config.contains_key(settings::SERVER_URL),
        key_override: !api_key_kind
            && auth.is_some_and(|a| a.source == Some(ProviderAuthSource::ByokApiKey)),
        auth_kind,
        gemini_key,
        identity,
    }
}

fn is_api_key_kind(kind: &str) -> bool {
    let plain: String = kind
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase();
    plain == "apikey"
}

fn text(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
#[path = "transfer_facts_tests.rs"]
mod tests;
