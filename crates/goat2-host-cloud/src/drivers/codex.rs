//! Codex Cloud. Declared here so accounts, addresses and the overview know the provider. It has no `capabilities` yet, so the
//! dispatcher answers `not_available` and never calls it.

use goat2_contracts::CloudAgentProviderIdKnown;
use goat2_host_engines::providers::cloud_accounts::CloudAccountRule;

use super::CloudAgentDriver;

pub struct CodexCloud;

impl CloudAgentDriver for CodexCloud {
    fn provider(&self) -> CloudAgentProviderIdKnown {
        CloudAgentProviderIdKnown::Codex
    }

    fn credential_rule(&self) -> CloudAccountRule {
        CloudAccountRule {
            driver: "codex",
            registry_agent: None,
            secret_setting: None,
        }
    }
}
