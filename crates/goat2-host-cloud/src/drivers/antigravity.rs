//! Antigravity Cloud. Declared here so accounts, addresses and the overview know the provider. It has no `capabilities` yet, so the
//! dispatcher answers `not_available` and never calls it.

use goat2_contracts::CloudAgentProviderIdKnown;
use goat2_host_engines::providers::cloud_accounts::CloudAccountRule;
use goat2_host_engines::providers::settings;

use super::CloudAgentDriver;

pub struct AntigravityCloud;

impl CloudAgentDriver for AntigravityCloud {
    fn provider(&self) -> CloudAgentProviderIdKnown {
        CloudAgentProviderIdKnown::Antigravity
    }

    /// Only a Gemini API key a person saved. The account's Google sign-in is for the Antigravity program alone and is never
    /// read or sent from here.
    fn credential_rule(&self) -> CloudAccountRule {
        CloudAccountRule {
            driver: "antigravity",
            registry_agent: None,
            secret_setting: Some(settings::API_KEY),
        }
    }
}
