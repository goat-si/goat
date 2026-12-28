//! The seam to the cloud agents runtime (`goat2-host-cloud`, layer 6), which the facade installs on
//! `HostOptions::cloud_runtime`.

use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::{
    CloudAgentModel, CloudAgentRequest, CloudAgentResult, CommandError, CommandValue, MachineRef,
};
use goat2_engine_api::ProviderTarget;
use goat2_host_engines::providers::account_start::AccountRefusal;
use goat2_host_engines::providers::cloud_accounts::{CloudAccountRow, CloudAccountRule};
use goat2_host_engines::providers::{InstalledCommand, Providers};

use crate::api::{CommandReply, Reason, command_error};

/// What the runtime may ask about this machine's provider accounts. [Providers] implements it.
pub trait CloudAccounts: Send + Sync {
    fn accounts(&self, rule: &CloudAccountRule) -> Vec<CloudAccountRow>;
    /// The models the account's own program lists, with the effort levels of each. Empty: not known.
    fn models(&self, _instance_id: &str) -> Vec<CloudAgentModel> {
        Vec::new()
    }
    /// Whether work may start on the account a person named.
    fn check(&self, rule: &CloudAccountRule, instance_id: &str) -> Result<(), AccountRefusal>;
    /// Whether a person may still act on a session of this account. A pause does not refuse it.
    fn check_session(
        &self,
        rule: &CloudAccountRule,
        instance_id: &str,
    ) -> Result<(), AccountRefusal>;
    /// Whether a step that adds cost may run on a session of this account. The host's provider policy refuses it, a pause does not.
    fn check_cost(&self, instance_id: &str) -> Result<(), AccountRefusal>;
    /// The account of work that names none.
    fn select(&self, rule: &CloudAccountRule) -> Result<String, AccountRefusal>;
    /// The program, environment and private home of an account that was checked. The error names no path.
    fn target(&self, instance_id: &str) -> Result<ProviderTarget, String>;
    /// The program and arguments of an ACP account, for a provider whose cloud is reached through its own program.
    fn agent_command<'a>(&'a self, _instance_id: &'a str) -> InstalledCommand<'a> {
        Box::pin(async { Err("This account has no program of its own.".to_owned()) })
    }
    fn secret_setting(&self, instance_id: &str, key: &str) -> Option<String>;
    /// Every stored provider secret, for redaction only.
    fn stored_secrets(&self) -> Vec<String>;
}

impl CloudAccounts for Providers {
    fn accounts(&self, rule: &CloudAccountRule) -> Vec<CloudAccountRow> {
        self.cloud_accounts(rule)
    }
    fn models(&self, instance_id: &str) -> Vec<CloudAgentModel> {
        self.cloud_models(instance_id)
    }
    fn check(&self, rule: &CloudAccountRule, instance_id: &str) -> Result<(), AccountRefusal> {
        self.check_cloud_account(rule, instance_id)
    }
    fn check_session(
        &self,
        rule: &CloudAccountRule,
        instance_id: &str,
    ) -> Result<(), AccountRefusal> {
        self.check_cloud_session_account(rule, instance_id)
    }
    fn check_cost(&self, instance_id: &str) -> Result<(), AccountRefusal> {
        (self.check_model_provider_allowed(instance_id)).map_err(|violation| AccountRefusal {
            reason: "provider_unavailable",
            message: violation.message,
            retry_at: None,
            retryable: false,
        })
    }
    fn select(&self, rule: &CloudAccountRule) -> Result<String, AccountRefusal> {
        self.select_cloud_account(rule)
    }
    fn target(&self, instance_id: &str) -> Result<ProviderTarget, String> {
        self.cloud_target(instance_id)
    }
    fn agent_command<'a>(&'a self, instance_id: &'a str) -> InstalledCommand<'a> {
        Box::pin(Providers::agent_command(self, instance_id))
    }
    fn secret_setting(&self, instance_id: &str, key: &str) -> Option<String> {
        Providers::secret_setting(self, instance_id, key)
    }
    fn stored_secrets(&self) -> Vec<String> {
        self.redaction_values()
    }
}

/// What the host lends the runtime for one request.
#[derive(Clone)]
pub struct CloudCall<'a> {
    pub accounts: &'a dyn CloudAccounts,
    /// This machine, which holds the accounts.
    pub holder: Option<MachineRef>,
}

/// Runs cloud agent steps with this machine's accounts.
#[async_trait]
pub trait CloudRuntimePort: Send + Sync + 'static {
    /// This build can start at least one provider's cloud agents.
    fn ready(&self) -> bool;
    async fn run(
        &self,
        call: CloudCall<'_>,
        request: &CloudAgentRequest,
    ) -> Result<CloudAgentResult, CommandError>;
}

/// Answers a `cloud_agent` command, or `not_available` on a host without the runtime.
pub async fn answer(
    runtime: Option<&Arc<dyn CloudRuntimePort>>,
    call: CloudCall<'_>,
    request: &CloudAgentRequest,
) -> CommandReply {
    let Some(runtime) = runtime else {
        return Err(command_error(
            Reason::NotAvailable,
            "Cloud agents are not available on this machine.",
        ));
    };
    let result = runtime.run(call, request).await?;
    Ok(CommandValue {
        cloud_agent: Some(Box::new(result)),
        ..CommandValue::default()
    })
}
