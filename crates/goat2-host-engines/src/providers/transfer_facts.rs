//! What the Google Workspace AI-transfer policy needs to know about one provider instance: which
//! sign-in it uses, whether a Gemini key is in play and who the account is.
//!
//! The values here can be raw keys and emails. They stay in memory, are never logged, and leave this
//! module only to be turned into keyed digests by the host.

use std::collections::BTreeMap;

use goat2_contracts::{ProviderAuthSource, ProviderProbeResult, ServerProviderAuthStatus};

use super::instances::merged_config;
use super::{ProviderInstance, Providers, settings, stored_keys, usage, usage_account};

/// Variables that carry a Gemini API key.
pub const GEMINI_KEY_ENV: [&str; 3] = [
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "GOOGLE_GENERATIVE_AI_API_KEY",
];

/// Variables that carry another vendor's credential, with the drivers that read them. An engine with
/// several vendors reads them all.
const CREDENTIAL_ENV: [(&str, &[&str]); 14] = [
    ("OPENAI_API_KEY", &["codex"]),
    ("CODEX_API_KEY", &["codex"]),
    ("ANTHROPIC_API_KEY", &["claudeAgent"]),
    ("ANTHROPIC_AUTH_TOKEN", &["claudeAgent"]),
    ("CLAUDE_CODE_OAUTH_TOKEN", &["claudeAgent"]),
    ("XAI_API_KEY", &["grok"]),
    ("OPENROUTER_API_KEY", &[]),
    ("GROQ_API_KEY", &[]),
    ("MISTRAL_API_KEY", &[]),
    ("DEEPSEEK_API_KEY", &[]),
    ("CEREBRAS_API_KEY", &[]),
    ("AZURE_OPENAI_API_KEY", &[]),
    ("AI_GATEWAY_API_KEY", &[]),
    ("OPENCODE_API_KEY", &[]),
];

/// Drivers that talk to one vendor, which is not Google.
const SINGLE_VENDOR: [&str; 5] = ["codex", "claudeAgent", "cursor", "grok", "muse"];

#[derive(Clone, PartialEq, Eq)]
pub enum GeminiKey {
    None,
    /// The exact key the instance uses. With several candidates it holds all of them, so replacing
    /// any one is a change.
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
        // The engine's own files are read below, so the lock is let go first.
        let (instance, secrets, probe, account) = {
            let state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut instances = state.instances.iter();
            (
                instances.find(|i| i.instance_id == instance_id)?.clone(),
                state.secrets.get(instance_id).cloned(),
                state.probes.get(instance_id).cloned(),
                usage::reported_account_id(&state, instance_id).map(str::to_owned),
            )
        };
        Some(facts_of(
            &instance,
            secrets.as_ref(),
            probe.as_ref(),
            account.as_deref(),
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
    // What the engine sees: a variable the instance sets, blank or not, hides the inherited one.
    let env = |name: &str| own(name).or_else(|| inherited(name));
    let env_keys: Vec<String> = GEMINI_KEY_ENV
        .iter()
        // Single-vendor drivers drop inherited keys of other vendors before they start.
        .filter_map(|name| text(if single_vendor { own(name) } else { env(name) }.as_deref()))
        .collect();
    let lists_gemini = auth.and_then(|a| a.uses_gemini_api);
    let own_server = instance.config.contains_key(settings::SERVER_URL);
    let stored = if own_server {
        None
    } else {
        stored_keys::read(driver, &env)
    };
    // A stored key counts before the next check lists its models.
    let google_stored = stored
        .as_ref()
        .is_some_and(|s| s.gemini.as_ref().is_none_or(|keys| !keys.is_empty()));
    let hidden = hides_sign_in(instance);
    let gemini_key = if hidden {
        GeminiKey::NotRuledOut
    } else if !env_keys.is_empty() || google_stored || lists_gemini == Some(true) {
        // The engine may prefer a key from its own files, so every candidate counts. It must also have
        // said that no other Google key is in use.
        let says_stored =
            lists_gemini == Some(true) && auth.and_then(|a| a.uses_stored_gemini_key) == Some(true);
        let mut keys = stored
            .as_ref()
            .filter(|_| says_stored)
            .and_then(|s| s.gemini.clone())
            .map(|keys| [keys, env_keys].concat())
            .unwrap_or_default();
        keys.sort();
        keys.dedup();
        if keys.is_empty() {
            GeminiKey::Unreadable
        } else {
            GeminiKey::Exact(keys.join("\n"))
        }
    } else if single_vendor || lists_gemini == Some(false) {
        GeminiKey::None
    } else {
        GeminiKey::NotRuledOut
    };

    let auth_kind = auth.and_then(|a| text(a.auth_type.as_deref()));
    let api_key_kind = auth_kind.as_deref().is_some_and(is_api_key_kind);
    let key_override =
        !api_key_kind && auth.is_some_and(|a| a.source == Some(ProviderAuthSource::ByokApiKey));
    // Every credential value that can be read: replacing one is another identity.
    let credentials = || {
        let several = matches!(driver, "pi" | "opencode");
        let mut found: Vec<String> = CREDENTIAL_ENV
            .iter()
            .filter(|(_, drivers)| several || drivers.contains(&driver))
            .filter(|(name, _)| own(name).is_none())
            .filter_map(|(name, _)| Some(format!("{name}={}", text(inherited(name).as_deref())?)))
            .collect();
        found.extend(
            secrets.into_iter().flatten().filter_map(|(name, value)| {
                Some(format!("{name}={}", text(Some(value.as_str()))?))
            }),
        );
        if driver == "codex" {
            let home = [settings::SHADOW_HOME_PATH, settings::HOME_PATH]
                .iter()
                .find_map(|key| text(instance.config.get(*key).map(String::as_str)));
            found.extend(stored_keys::codex_api_key(home.as_deref(), &env));
        }
        found
    };
    let account = text(reported_account);
    let identity = auth.filter(|_| !hidden).and_then(|a| {
        if let Some(stored) = &stored {
            let mut named = stored.identity.clone()?;
            if let GeminiKey::Exact(keys) = &gemini_key {
                named.push(format!("gemini:{keys}"));
            }
            named.extend(credentials());
            return (!named.is_empty()).then_some(named);
        }
        if usage_account::needs_account_id(driver) && !api_key_kind {
            // One email can hold several accounts, so wait for the account id.
            return account.clone().map(|id| vec!["account".to_owned(), id]);
        }
        let email = text(a.email.as_deref()).map(|e| e.to_lowercase());
        let workspace = text(a.workspace_id.as_deref());
        if api_key_kind {
            let keys = credentials();
            // Nothing tells this key from the next one, so nothing can be bound to it.
            if email.is_none() && workspace.is_none() && keys.is_empty() {
                return None;
            }
            let named = [email, workspace].map(Option::unwrap_or_default);
            return Some([vec!["api-key".to_owned()], named.to_vec(), keys].concat());
        }
        let named = vec!["email".to_owned(), email?, workspace.unwrap_or_default()];
        let keys = if key_override {
            credentials()
        } else {
            Vec::new()
        };
        // Another key is in use, and nothing here can name it.
        if key_override && keys.is_empty() {
            return None;
        }
        Some([named, keys].concat())
    });
    TransferFacts {
        driver: driver.to_owned(),
        vendor: None,
        plan: auth.and_then(|a| text(a.plan_tier.as_deref())),
        custom_endpoint: auth.is_some_and(|a| a.endpoint.is_some()) || own_server,
        key_override,
        auth_kind,
        gemini_key,
        identity,
    }
}

/// Whether Pi, or an engine built on it, gets a key or an extension as a launch argument. Such a key
/// wins over every stored one, an extension can bring its own, and the check runs without either.
fn hides_sign_in(instance: &ProviderInstance) -> bool {
    matches!(instance.driver.as_str(), "pi" | "omo" | "mhc")
        && instance
            .config
            .get(settings::LAUNCH_ARGS)
            .is_some_and(|args| {
                settings::tokenize_launch_args(args).iter().any(|arg| {
                    let name = arg.split_once('=').map_or(arg.as_str(), |(name, _)| name);
                    matches!(name, "--api-key" | "--extension" | "-e")
                })
            })
}

fn is_api_key_kind(kind: &str) -> bool {
    let plain: String = kind
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase();
    plain == "apikey"
}

pub(super) fn text(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
#[path = "transfer_facts_tests.rs"]
mod tests;
