//! One driver per provider. A driver talks to its provider and nothing else: accounts, caching, storing, redaction and
//! the rules about waking a machine are the dispatcher's.

mod antigravity;
mod claude;
mod codex;
mod devin;
mod grok;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    CloudAgentAccessBasis, CloudAgentCapabilities, CloudAgentControl, CloudAgentLifecycle,
    CloudAgentProviderIdKnown, CloudAgentRepoAccess, CloudAgentRepoVisibility,
    CloudAgentResourceSample, CloudAgentSpawnRequest,
};
use goat2_engine_api::ProviderTarget;
use goat2_host_engines::providers::cloud_accounts::CloudAccountRule;
use goat2_host_ports::cloud::CloudAccounts;
use serde::{Deserialize, Serialize};

use crate::cloud::net::CloudHttp;
use crate::cloud::repos::Repository;
use crate::cloud::sessions::SessionRow;

/// Whether a call may wake a sleeping machine, which can cost money.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudWakePolicy {
    /// Answer from what the provider reports without its machine. Every read and every step that is not meant to wake.
    ReadOnlyCached,
    /// A person asked for a step that needs the machine.
    AllowWake,
}

/// What a driver gets for one call. It holds credentials, so it has no `Debug`.
pub struct DriverCall<'a> {
    pub account_id: String,
    /// The account's program, environment and private home.
    pub target: ProviderTarget,
    pub wake: CloudWakePolicy,
    /// The whole request ends here. The dispatcher drops the call then.
    pub deadline: tokio::time::Instant,
    pub http: CloudHttp,
    accounts: &'a dyn CloudAccounts,
    secrets: Mutex<Vec<String>>,
}

impl<'a> DriverCall<'a> {
    pub fn new(
        provider: CloudAgentProviderIdKnown,
        account_id: &str,
        target: ProviderTarget,
        accounts: &'a dyn CloudAccounts,
        wake: CloudWakePolicy,
        deadline: tokio::time::Instant,
    ) -> Self {
        Self {
            account_id: account_id.to_owned(),
            target,
            wake,
            deadline,
            http: CloudHttp::new(provider, deadline),
            accounts,
            secrets: Mutex::default(),
        }
    }

    /// One secret setting of the account (an API key). Kept out of every answer, log line and file.
    pub fn secret_setting(&self, key: &str) -> Option<String> {
        let value = self.accounts.secret_setting(&self.account_id, key)?;
        self.keep_secret(&value);
        Some(value)
    }

    /// Registers a credential the driver read itself, for example from the provider's own sign-in file. Call it before
    /// the credential is used, so an answer that repeats it is redacted.
    pub fn keep_secret(&self, value: &str) {
        self.secrets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(value.to_owned());
    }

    pub(crate) fn kept_secrets(&self) -> Vec<String> {
        self.secrets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// Why a driver did not do what it was asked. Messages come from the provider and are redacted by the dispatcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriverError {
    /// This GOAT version has no working driver for the provider.
    NotAvailable,
    /// The provider refused, and nothing happened there.
    Refused(String),
    /// The account may not do this: signed out, no access to the repository, or no permission.
    AccessRefused(String),
    /// The provider asked to wait.
    RateLimited {
        retry_after: Option<Duration>,
        message: String,
    },
    /// The machine sleeps and [CloudWakePolicy::ReadOnlyCached] does not allow waking it.
    WouldWake,
    /// The provider may have done it: a timeout or a lost answer after the request was sent.
    Unconfirmed(String),
}

/// What the provider says about one repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbedRepo {
    pub access: CloudAgentRepoAccess,
    pub basis: Option<CloudAgentAccessBasis>,
    pub visibility: CloudAgentRepoVisibility,
    /// Where a person can fix it. Dropped unless it is on the provider's list of install pages.
    pub action_url: Option<String>,
}

/// What a provider reports about a session. Absent fields keep what is known.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionUpdate {
    pub lifecycle: Option<CloudAgentLifecycle>,
    pub session_id: Option<String>,
    pub title: Option<String>,
    pub branch: Option<String>,
    pub pull_request_url: Option<String>,
    pub keep_awake: Option<bool>,
    pub spent_cents: Option<u32>,
    pub max_cost_cents: Option<u32>,
    pub resources: Option<CloudAgentResourceSample>,
    pub message: Option<String>,
    /// Where to go on reading the provider's stream. Opaque, stored with the session.
    pub stream_position: Option<String>,
}

/// One provider's cloud agents.
#[async_trait]
pub trait CloudAgentDriver: Send + Sync + 'static {
    fn provider(&self) -> CloudAgentProviderIdKnown;

    /// Which accounts are this provider's, and which credential its cloud takes.
    fn credential_rule(&self) -> CloudAccountRule;

    /// What the provider offers. None: this GOAT version cannot start it, and no other method is called.
    fn capabilities(&self) -> Option<CloudAgentCapabilities> {
        None
    }

    /// One answer per repository, in order.
    async fn probe_repos(
        &self,
        _call: &DriverCall<'_>,
        _repos: &[Repository],
    ) -> Result<Vec<ProbedRepo>, DriverError> {
        Err(DriverError::NotAvailable)
    }

    async fn spawn(
        &self,
        _call: &DriverCall<'_>,
        _input: &CloudAgentSpawnRequest,
        _repos: &[Repository],
    ) -> Result<SessionUpdate, DriverError> {
        Err(DriverError::NotAvailable)
    }

    async fn read_session(
        &self,
        _call: &DriverCall<'_>,
        _known: &SessionRow,
    ) -> Result<SessionUpdate, DriverError> {
        Err(DriverError::NotAvailable)
    }

    async fn control(
        &self,
        _call: &DriverCall<'_>,
        _known: &SessionRow,
        _control: &CloudAgentControl,
    ) -> Result<SessionUpdate, DriverError> {
        Err(DriverError::NotAvailable)
    }
}

/// Every driver of this build.
pub fn all() -> Vec<Arc<dyn CloudAgentDriver>> {
    vec![
        Arc::new(devin::DevinCloud),
        Arc::new(grok::GrokCloud),
        Arc::new(codex::CodexCloud),
        Arc::new(claude::ClaudeCloud),
        Arc::new(antigravity::AntigravityCloud),
    ]
}
