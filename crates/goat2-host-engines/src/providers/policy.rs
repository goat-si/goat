//! `allowed_model_providers` host governance policy enforcement (PRD Part 2).
//!
//! Fail-closed guarantees:
//! - When `settings.json` failed to load authoritatively (any read issue other than partial
//!   `McpServers`, where `unreadable_defaults()` left `allowed_model_providers` empty), EVERY
//!   model provider start/selection fails closed with [`ERR_MODEL_PROVIDER_NOT_ALLOWED`] so a
//!   corrupt settings file can never silently widen an allowlist to unrestricted.
//! - When `settings.json` is authoritative and `allowed_model_providers` is empty, all configured
//!   enabled providers are allowed (default, backward compatible).
//! - When `allowed_model_providers` is non-empty, only providers whose `instance_id`, `driver`, or
//!   `acp_agent_id` matches an allowlisted entry (trimmed case-insensitive ASCII exact match) are
//!   permitted; every other provider is refused fail-closed.

use std::sync::Arc;

use goat2_contracts::allowed_model_providers::provider_is_allowed;
use goat2_contracts::{HostSettingsReadIssue, HostSettingsReadIssueKind};
use goat2_host_kit::settings::SettingsStore;

use super::{ProviderInstance, Providers};

/// Canonical fail-closed error reason when a provider is rejected by `allowedModelProviders`.
pub const ERR_MODEL_PROVIDER_NOT_ALLOWED: &str = "model_provider_not_allowed";

pub use goat2_engine_api::service_tier_policy::{
    ERR_SERVICE_TIER_POLICY_DENIED, ServiceTierPolicyError,
    normalize_saved_model_selection as normalize_legacy_model_selection,
    validate_model_selection as check_model_service_tier_policy,
};

/// Failure details returned when a provider violates [`ModelProviderPolicy`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelProviderPolicyViolation {
    pub instance_id: String,
    pub driver: Option<String>,
    pub message: String,
}

impl std::fmt::Display for ModelProviderPolicyViolation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ModelProviderPolicyViolation {}

/// Pure policy snapshot evaluated against a candidate provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelProviderPolicy {
    pub allowed_model_providers: Vec<String>,
    /// `false` when `settings.json` was unreadable or a newer version (so defaults must fail closed).
    pub authoritative: bool,
}

impl ModelProviderPolicy {
    /// Build a live snapshot from [`SettingsStore`]. Partial `McpServers` read issues preserve all
    /// top-level settings including `allowedModelProviders`; any whole-file read failure sets
    /// `authoritative = false` so policy evaluation fails closed.
    pub fn from_settings_store(store: &SettingsStore) -> Self {
        let authoritative = is_policy_authoritative(store.read_issue().as_ref());
        let allowed_model_providers = if authoritative {
            store.get().allowed_model_providers
        } else {
            Vec::new()
        };
        Self {
            allowed_model_providers,
            authoritative,
        }
    }

    /// Evaluate whether `instance_id` (with optional `driver` and `acp_agent_id`) may run.
    pub fn check(
        &self,
        instance_id: &str,
        driver: Option<&str>,
        acp_agent_id: Option<&str>,
    ) -> Result<(), ModelProviderPolicyViolation> {
        if !self.authoritative {
            return Err(ModelProviderPolicyViolation {
                instance_id: instance_id.to_owned(),
                driver: driver.map(str::to_owned),
                message: format!(
                    "Provider '{instance_id}' is blocked because host settings could not be read authoritatively (allowedModelProviders fails closed)."
                ),
            });
        }
        if provider_is_allowed(
            &self.allowed_model_providers,
            instance_id,
            driver,
            acp_agent_id,
        ) {
            return Ok(());
        }
        Err(ModelProviderPolicyViolation {
            instance_id: instance_id.to_owned(),
            driver: driver.map(str::to_owned),
            message: format!(
                "Provider '{instance_id}' is not allowed by this host's allowedModelProviders policy."
            ),
        })
    }
}

fn is_policy_authoritative(issue: Option<&HostSettingsReadIssue>) -> bool {
    match issue {
        None => true,
        Some(issue) => issue.kind == HostSettingsReadIssueKind::McpServers,
    }
}

impl Providers {
    /// Attach the host's live interactive UI eligibility policy to every registered built-in
    /// engine factory so CLI `ui_request` prompts only open on eligible owner threads.
    pub fn set_interactive_ui_policy(
        &self,
        policy: Arc<dyn goat2_engine_api::InteractiveUiPolicy>,
    ) {
        for factory in self.factories.values() {
            factory.set_interactive_ui_policy(Arc::clone(&policy));
        }
    }

    /// Attach the host's [`SettingsStore`] once during host startup so `allowedModelProviders` is
    /// enforced dynamically on every engine start and provider selection.
    pub fn attach_settings_store(&self, store: Arc<SettingsStore>) {
        let _ = self.settings.set(store);
    }

    /// Current [`ModelProviderPolicy`] snapshot (unrestricted when no [`SettingsStore`] is attached,
    /// e.g. standalone unit tests of `Providers`).
    pub fn model_provider_policy(&self) -> ModelProviderPolicy {
        match self.settings.get() {
            Some(store) => ModelProviderPolicy::from_settings_store(store),
            None => ModelProviderPolicy {
                allowed_model_providers: Vec::new(),
                authoritative: true,
            },
        }
    }

    /// Enforce `allowedModelProviders` for a resolved [`ProviderInstance`].
    pub(super) fn check_instance_allowed(
        &self,
        instance: &ProviderInstance,
    ) -> Result<(), ModelProviderPolicyViolation> {
        self.model_provider_policy().check(
            &instance.instance_id,
            Some(instance.driver.as_str()),
            instance.acp_agent_id.as_deref(),
        )
    }

    /// Enforce `allowedModelProviders` for an instance ID (looking up its driver & ACP agent ID if
    /// registered; unknown IDs are still checked directly against the allowlist and fail closed
    /// when settings are unreadable or the allowlist is non-empty).
    pub fn check_model_provider_allowed(
        &self,
        instance_id: &str,
    ) -> Result<(), ModelProviderPolicyViolation> {
        let meta = self.instance(instance_id);
        let driver = meta.as_ref().map(|i| i.driver.as_str());
        let acp_agent_id = meta.as_ref().and_then(|i| i.acp_agent_id.as_deref());
        self.model_provider_policy()
            .check(instance_id, driver, acp_agent_id)
    }

    /// Validate that `instance_id` exists, is enabled in provider settings, and is allowed by
    /// `allowedModelProviders`. Returns `Err((is_policy_denied, message))`.
    pub fn validate_instance_enabled_and_allowed(
        &self,
        instance_id: &str,
    ) -> Result<(), (bool, String)> {
        if let Some(refusal) = self.retired_refusal(instance_id) {
            return Err((false, refusal));
        }
        match self.instance(instance_id) {
            None => Err((false, format!("No provider instance {instance_id}."))),
            Some(instance) if !instance.enabled => Err((
                false,
                format!("provider {instance_id} is turned off in settings"),
            )),
            Some(instance) => self
                .check_instance_allowed(&instance)
                .map_err(|v| (true, v.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn empty_authoritative_allowlist_allows_all() {
        let policy = ModelProviderPolicy {
            allowed_model_providers: Vec::new(),
            authoritative: true,
        };
        assert!(policy.check("codex", Some("codex"), None).is_ok());
        assert!(
            policy
                .check("antigravity", Some("antigravity"), None)
                .is_ok()
        );
    }

    #[test]
    fn non_empty_allowlist_refuses_unlisted_providers_fail_closed() {
        let policy = ModelProviderPolicy {
            allowed_model_providers: vec!["claudeAgent".into(), "codex-work".into()],
            authoritative: true,
        };
        assert!(policy.check("claude", Some("claudeAgent"), None).is_ok());
        assert!(policy.check("codex-work", Some("codex"), None).is_ok());

        let err = policy
            .check("codex", Some("codex"), None)
            .expect_err("default codex must be rejected when only codex-work is listed");
        assert_eq!(err.instance_id, "codex");
        assert!(err.message.contains("allowedModelProviders"));

        let err2 = policy
            .check("antigravity", Some("antigravity"), None)
            .expect_err("unlisted provider must be rejected");
        assert_eq!(err2.instance_id, "antigravity");
    }

    #[test]
    fn unreadable_settings_file_fails_closed_even_when_defaults_are_empty() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("settings.json"), "{ not valid json").expect("write");
        let store = Arc::new(SettingsStore::open(dir.path()));
        assert!(!store.is_authoritative());

        let providers = Providers::open(dir.path(), BTreeMap::new());
        providers.attach_settings_store(store);

        let err = providers
            .check_model_provider_allowed("codex")
            .expect_err("corrupt settings.json must fail closed");
        assert!(err.message.contains("fails closed"));
    }

    #[test]
    fn live_settings_update_enforces_and_relaxes_policy_immediately() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = Arc::new(SettingsStore::open(dir.path()));
        let providers = Providers::open(dir.path(), BTreeMap::new());
        providers.attach_settings_store(Arc::clone(&store));

        // Initially unrestricted.
        assert!(providers.check_model_provider_allowed("codex").is_ok());
        assert!(
            providers
                .check_model_provider_allowed("claudeAgent")
                .is_ok()
        );

        // Restrict to claudeAgent only.
        store
            .update(|s| s.allowed_model_providers = vec!["claudeAgent".into()])
            .expect("update allowlist");
        assert!(
            providers
                .check_model_provider_allowed("claudeAgent")
                .is_ok()
        );
        assert!(providers.check_model_provider_allowed("codex").is_err());

        // Clear allowlist back to unrestricted.
        store
            .update(|s| s.allowed_model_providers.clear())
            .expect("clear allowlist");
        assert!(providers.check_model_provider_allowed("codex").is_ok());
    }
}
