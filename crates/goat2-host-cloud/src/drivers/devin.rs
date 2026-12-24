//! Devin Cloud. Declared here so accounts, addresses and the overview know the provider. It has no `capabilities` yet, so the
//! dispatcher answers `not_available` and never calls it.

use goat2_contracts::CloudAgentProviderIdKnown;
use goat2_engine_acp::registry::agents::AgentKind;
use goat2_host_engines::providers::ACP_REGISTRY;
use goat2_host_engines::providers::cloud_accounts::CloudAccountRule;

use super::CloudAgentDriver;

pub struct DevinCloud;

impl CloudAgentDriver for DevinCloud {
    fn provider(&self) -> CloudAgentProviderIdKnown {
        CloudAgentProviderIdKnown::Devin
    }

    fn credential_rule(&self) -> CloudAccountRule {
        CloudAccountRule {
            driver: ACP_REGISTRY,
            registry_agent: Some(AgentKind::Devin),
            secret_setting: None,
        }
    }
}
