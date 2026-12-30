//! One driver per provider. A driver talks to its provider and nothing else: accounts, caching, storing, redaction and
//! the rules about waking a machine are the dispatcher's.

mod antigravity;
mod claude;
mod codex;
mod devin;
mod grok;
mod shared;

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    CloudAgentAccessBasis, CloudAgentCapabilities, CloudAgentControl, CloudAgentDiffStats,
    CloudAgentLifecycle, CloudAgentModel, CloudAgentProviderIdKnown, CloudAgentRepoAccess,
    CloudAgentRepoVisibility, CloudAgentResourceSample, CloudAgentSpawnRequest,
};
use goat2_engine_api::ProviderTarget;
use goat2_host_engines::providers::cloud_accounts::CloudAccountRule;
use goat2_host_ports::cloud::CloudAccounts;
use serde::{Deserialize, Serialize};

use crate::cloud::net::CloudHttp;
use crate::cloud::record::SessionRecord;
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
    /// The session's row and turn. None for a read or a repository check.
    pub record: Option<SessionRecord>,
    accounts: &'a dyn CloudAccounts,
    secrets: Mutex<Vec<String>>,
    models: Mutex<Vec<CloudAgentModel>>,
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
            record: None,
            accounts,
            secrets: Mutex::default(),
            models: Mutex::default(),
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

    /// Keeps the models the provider's cloud just named for this account, so the overview can offer them. A blank or repeated name is
    /// left out: clients take the blank one for the provider's own default.
    pub fn learn_models(&self, mut models: Vec<CloudAgentModel>) {
        let mut ids = HashSet::new();
        models.retain(|model| !model.id.trim().is_empty() && ids.insert(model.id.clone()));
        for model in &mut models {
            let mut levels = HashSet::new();
            let new = |level: &String| !level.trim().is_empty() && levels.insert(level.clone());
            model.efforts.retain(new);
        }
        *self.models.lock().unwrap_or_else(PoisonError::into_inner) = models;
    }

    pub(crate) fn learned_models(&self) -> Vec<CloudAgentModel> {
        std::mem::take(&mut *self.models.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// The program and arguments of the account's agent.
    pub async fn agent_command(&self) -> Result<goat2_engine_api::LaunchSpec, DriverError> {
        let command = self.accounts.agent_command(&self.account_id).await;
        command.map_err(DriverError::Refused)
    }

    /// Writes the provider's id of a session that is about to start. Call it before the message that starts work is sent: whatever
    /// happens then, a person can read and stop the session.
    pub async fn started(&self, session_id: &str) {
        if let Some(record) = &self.record {
            let update = SessionUpdate {
                session_id: Some(session_id.to_owned()),
                ..SessionUpdate::default()
            };
            record.settle(update).await;
        }
    }

    /// Refuses once a person asked to end the session's work. Call it right before every message that makes the session work.
    pub fn may_send(&self) -> Result<(), DriverError> {
        match &self.record {
            Some(record) if record.halted() => Err(DriverError::Refused(
                "The session was stopped meanwhile, so nothing was sent.".into(),
            )),
            _ => Ok(()),
        }
    }

    /// What is left of the request.
    pub fn left(&self) -> Duration {
        (self.deadline).saturating_duration_since(tokio::time::Instant::now())
    }

    pub(crate) fn kept_secrets(&self) -> Vec<String> {
        self.secrets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// A variable of the account's launch environment that is not blank.
pub(crate) fn variable(target: &ProviderTarget, name: &str) -> Option<String> {
    let variables = &target.launch.as_ref()?.env;
    (variables.iter())
        .find(|(set, _)| goat2_engine_api::process::env_name_matches(set, name))
        .map(|(_, value)| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// Why a driver did not do what it was asked. Messages come from the provider and are redacted by the dispatcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriverError {
    /// This GOAT version has no working driver for the provider.
    NotAvailable,
    /// The provider refused, and nothing happened there. A start that answers this, [Self::AccessRefused] or [Self::RateLimited] loses its
    /// row, so use them only when it is certain that nothing runs.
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

/// Something that happened in a session's conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Said {
    /// A whole message in the agent's own words. What GOAT says about a session is a [SessionUpdate::message] only.
    Agent(String),
    /// Tools the agent used since the message before.
    Steps(u32),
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
    /// The message is GOAT's own, so it is not shown as the agent's words.
    #[serde(default)]
    pub is_note: bool,
    /// What was said since the last look, in order. A message that is read once more is kept once.
    #[serde(default)]
    pub said: Vec<Said>,
    pub diff_stats: Option<CloudAgentDiffStats>,
    /// Where to go on reading the provider's stream. Opaque, stored with the session.
    pub stream_position: Option<String>,
}

/// What this machine knows about the models of one account. Each list is empty when it is not known.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KnownModels {
    /// What the provider's cloud named when it was last asked about the account ([DriverCall::learn_models]).
    pub cloud: Vec<CloudAgentModel>,
    /// What the account's own program lists on this machine.
    pub program: Vec<CloudAgentModel>,
}

/// One provider's cloud agents.
#[async_trait]
pub trait CloudAgentDriver: Send + Sync + 'static {
    fn provider(&self) -> CloudAgentProviderIdKnown;

    /// Which accounts are this provider's, and which credential its cloud takes.
    fn credential_rule(&self) -> CloudAccountRule;

    /// Whether the next three answers depend on the account. Preparing an account's target can touch its folders, so it is done only
    /// for a driver that says so.
    fn asks_account(&self) -> bool {
        false
    }

    /// What an account that fits the rule still lacks for the provider's cloud, as the rest of a sentence that begins with the
    /// account, and what to do about it. Such an account is never used. Reads nothing but the target.
    fn missing(&self, _target: &ProviderTarget) -> Option<&'static str> {
        None
    }

    /// What the provider offers. None: this GOAT version cannot start it, and no other method is called.
    fn capabilities(&self) -> Option<CloudAgentCapabilities> {
        None
    }

    /// What the provider offers this account, where that depends on how the account signs in.
    fn capabilities_of(&self, _target: &ProviderTarget) -> Option<CloudAgentCapabilities> {
        self.capabilities()
    }

    /// The models a start on this account can name. Empty: the ones of [Self::capabilities]. The target is there for a driver that
    /// [asks for it](Self::asks_account).
    fn models_of(
        &self,
        _target: Option<&ProviderTarget>,
        known: KnownModels,
    ) -> Vec<CloudAgentModel> {
        known.cloud
    }

    /// What to do instead of a message or a stop that this account cannot send.
    fn instead(&self, _target: &ProviderTarget) -> Option<&'static str> {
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
        Arc::new(devin::DevinCloud::default()),
        Arc::new(grok::GrokCloud::default()),
        Arc::new(codex::CodexCloud),
        Arc::new(claude::ClaudeCloud),
        Arc::new(antigravity::AntigravityCloud),
    ]
}
