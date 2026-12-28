//! Runs one cloud agent step: picks the account, applies the shared rules, calls the provider's driver and redacts what
//! comes back.
#![allow(clippy::result_large_err)] // reason: CommandError is the shared error every command answers with

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::Utc;
use futures_util::future::join_all;
use goat2_contracts::{
    AgentSurfaceErrorCode, CloudAgentAccountAccess, CloudAgentAccountState, CloudAgentAlternative,
    CloudAgentCapabilities, CloudAgentControl, CloudAgentInvalidateReasonKnown,
    CloudAgentLifecycle, CloudAgentPreflightRequest, CloudAgentProviderIdKnown,
    CloudAgentProviderOverview, CloudAgentRepoAccess, CloudAgentRepoPreflight,
    CloudAgentRepoResult, CloudAgentRepoVisibility, CloudAgentRequest, CloudAgentResult,
    CloudAgentSessionState, CloudAgentSpawnRequest, CommandError, ProviderInstanceId,
};
use goat2_engine_api::ProviderTarget;
use goat2_host_engines::providers::account_start::AccountRefusal;
use goat2_host_ports::api::{Reason, command_error};
use goat2_host_ports::cloud::{CloudCall, CloudRuntimePort};
use tokio::sync::OnceCell;
use tokio::time::Instant;

use super::lifecycle::settle_run;
use super::preflight::{Checked, Mark, PreflightCache, SlotKey};
use super::record::{MAX_TEXT, SessionRecord, apply_answer, plain_id, time};
use super::redact::Redactor;
use super::repos::{self, Repository, Target};
use super::sessions::{SessionBook, SessionRow};
use super::timeline::Note;
use super::turns::Turns;
use super::urls;
use crate::drivers::{
    self, CloudAgentDriver, CloudWakePolicy, DriverCall, DriverError, KnownModels, ProbedRepo,
};

/// The whole request, other accounts included. A call from another machine ends after 30 seconds, dial included.
const REQUEST_TIME: Duration = Duration::from_secs(20);
/// Other accounts asked in one preflight.
const MAX_SIBLINGS: usize = 4;
const PAGE: u32 = 50;

/// How one account reaches its provider's cloud.
#[derive(Default)]
struct Way {
    /// What it still lacks to be used at all.
    lacks: Option<&'static str>,
    can: Option<CloudAgentCapabilities>,
    /// What to do in place of a step it cannot take.
    instead: Option<&'static str>,
    /// Only for a driver that asks for it.
    target: Option<ProviderTarget>,
}

type Answer<T> = Result<T, CommandError>;
type Driver = Arc<dyn CloudAgentDriver>;

/// The cloud agents runtime. The facade installs it on `HostOptions::cloud_runtime`.
pub struct CloudRuntimeDispatch {
    data_dir: PathBuf,
    drivers: Vec<Driver>,
    preflight: PreflightCache,
    book: OnceCell<Arc<SessionBook>>,
    turns: Turns,
    /// How long a whole request may take.
    time: Duration,
}

fn precondition(reason: &str, message: impl Into<String>) -> CommandError {
    CommandError {
        code: AgentSurfaceErrorCode::FailedPrecondition,
        reason: reason.to_owned(),
        ..command_error(Reason::NotAvailable, message)
    }
}

fn account_refused(refusal: AccountRefusal) -> CommandError {
    CommandError {
        retryable: refusal.retryable,
        details: (refusal.retry_at).map(|at| serde_json::json!({ "retryAt": at })),
        ..precondition(refusal.reason, refusal.message)
    }
}

fn credential_missing(account: &str, lacks: &str) -> CommandError {
    precondition("credential_missing", format!("Account {account} {lacks}"))
}

fn after(wait: Duration) -> String {
    time(Utc::now() + wait)
}

fn wire(id: CloudAgentProviderIdKnown) -> String {
    goat2_contracts::CloudAgentProviderId::from(id)
        .as_str()
        .to_owned()
}

/// What a driver's error means to the caller. The text is redacted already.
fn driver_error(error: DriverError, id: Option<&str>) -> CommandError {
    match error {
        DriverError::NotAvailable => not_available(),
        DriverError::Refused(message) => precondition("provider_refused", message),
        DriverError::AccessRefused(message) => precondition("access_refused", message),
        DriverError::RateLimited {
            retry_after,
            message,
        } => CommandError {
            code: AgentSurfaceErrorCode::ResourceExhausted,
            details: retry_after.map(|wait| serde_json::json!({ "retryAt": after(wait) })),
            ..precondition("rate_limited", message)
        },
        DriverError::WouldWake => precondition(
            "would_wake",
            "The session's machine sleeps, and this step does not wake it.",
        ),
        DriverError::Unconfirmed(message) => CommandError {
            details: id.map(|id| serde_json::json!({ "id": id })),
            ..command_error(
                Reason::UnknownOutcome,
                format!(
                    "{message} It may have happened. Look at the session at the provider before trying again."
                ),
            )
        },
    }
}

/// A read that brought nothing. It changed nothing either, so it can be repeated.
fn unread(message: String) -> CommandError {
    CommandError {
        reason: "provider_unreachable".to_owned(),
        retryable: true,
        ..command_error(Reason::NotAvailable, message)
    }
}

fn not_available() -> CommandError {
    command_error(
        Reason::NotAvailable,
        "This GOAT version cannot run cloud agents of this provider.",
    )
}

/// Runs a driver step until the request's deadline, and redacts its error.
async fn driven<T>(
    driver_call: &DriverCall<'_>,
    call: &CloudCall<'_>,
    step: impl Future<Output = Result<T, DriverError>>,
) -> (Result<T, DriverError>, Redactor) {
    let result = tokio::time::timeout_at(driver_call.deadline, step)
        .await
        .unwrap_or_else(|_| {
            Err(DriverError::Unconfirmed(
                "The provider did not answer in time.".into(),
            ))
        });
    let redactor = Redactor::new(call.accounts.stored_secrets(), driver_call.kept_secrets());
    let text =
        |message: String| -> String { redactor.text(&message).chars().take(MAX_TEXT).collect() };
    let result = result.map_err(|error| match error {
        DriverError::Refused(message) => DriverError::Refused(text(message)),
        DriverError::AccessRefused(message) => DriverError::AccessRefused(text(message)),
        DriverError::RateLimited {
            retry_after,
            message,
        } => DriverError::RateLimited {
            retry_after,
            message: text(message),
        },
        DriverError::Unconfirmed(message) => DriverError::Unconfirmed(text(message)),
        error @ (DriverError::NotAvailable | DriverError::WouldWake) => error,
    });
    (result, redactor)
}

/// Why a control cannot be sent to this provider or to a session in this state. instead is what to do when the account takes no
/// messages or stops.
fn control_refusal(
    can: &CloudAgentCapabilities,
    instead: Option<&str>,
    state: &CloudAgentSessionState,
    control: &CloudAgentControl,
) -> Option<CommandError> {
    use CloudAgentControl as C;
    let never = match control {
        C::Send { .. } => can.send == Some(false),
        C::Stop {} => can.stop == Some(false),
        _ => false,
    };
    if never {
        let text = instead
            .unwrap_or("GOAT cannot send this step to the provider. Use the session's page there.");
        return Some(precondition("not_supported", text));
    }
    let supported = match control {
        C::Send { .. } => can.steer || state.lifecycle != CloudAgentLifecycle::Running,
        C::Sleep {} | C::Wake {} => can.sleep,
        C::KeepAwake {} | C::CancelKeepAwake {} => can.keep_awake,
        C::RaiseBudgetAndResume { .. } => can.spending_limit,
        C::Stop {} => true,
    };
    if !supported {
        return Some(precondition(
            "not_supported",
            "The provider does not offer this step.",
        ));
    }
    let asleep = state.lifecycle == CloudAgentLifecycle::Sleeping;
    let sends_quietly = matches!(control, C::Send { allow_wake, .. } if !allow_wake);
    (asleep && sends_quietly).then(|| driver_error(DriverError::WouldWake, None))
}

/// Whether a control ends the session's work. It adds no cost, and nothing is sent to the session after it.
fn ends_work(control: &CloudAgentControl) -> bool {
    matches!(
        control,
        CloudAgentControl::Sleep {} | CloudAgentControl::Stop {}
    )
}

fn adds_cost(control: &CloudAgentControl) -> bool {
    !ends_work(control) && !matches!(control, CloudAgentControl::CancelKeepAwake {})
}

fn busy() -> CommandError {
    CommandError {
        retryable: true,
        ..precondition(
            "session_busy",
            "Another step of this session is still running. Nothing was sent. Try again in a moment.",
        )
    }
}

fn wake_policy(control: &CloudAgentControl) -> CloudWakePolicy {
    use CloudAgentControl as C;
    match control {
        C::Send {
            allow_wake: true, ..
        }
        | C::Wake {}
        | C::RaiseBudgetAndResume { .. } => CloudWakePolicy::AllowWake,
        C::Send { .. } | C::Sleep {} | C::KeepAwake {} | C::CancelKeepAwake {} | C::Stop {} => {
            CloudWakePolicy::ReadOnlyCached
        }
    }
}

impl CloudRuntimeDispatch {
    pub fn new(data_dir: PathBuf) -> Self {
        Self::with_drivers(data_dir, drivers::all())
    }

    pub fn with_drivers(data_dir: PathBuf, drivers: Vec<Driver>) -> Self {
        Self {
            data_dir,
            drivers,
            preflight: PreflightCache::default(),
            book: OnceCell::new(),
            turns: Turns::default(),
            time: REQUEST_TIME,
        }
    }

    /// For tests with real programs, which start slowly on a busy machine. Those tests are Unix only.
    #[cfg(all(test, unix))]
    pub(crate) fn taking(mut self, time: Duration) -> Self {
        self.time = time;
        self
    }

    /// The driver of a provider this build can use.
    fn driver(&self, id: CloudAgentProviderIdKnown) -> Answer<(&Driver, CloudAgentCapabilities)> {
        let driver = self.drivers.iter().find(|driver| driver.provider() == id);
        driver
            .and_then(|driver| Some((driver, driver.capabilities()?)))
            .ok_or_else(not_available)
    }

    /// The session list, read once. A file that cannot be read fails every step that needs it, and stays as it is.
    async fn book(&self) -> Answer<Arc<SessionBook>> {
        let open = || async {
            let dir = self.data_dir.clone();
            let opened = tokio::task::spawn_blocking(move || SessionBook::open(&dir)).await;
            opened.map_err(std::io::Error::other)?.map(Arc::new)
        };
        self.book
            .get_or_try_init(open)
            .await
            .cloned()
            .map_err(|error| {
                tracing::error!(%error, "the list of cloud sessions could not be read");
                command_error(
                    Reason::Internal,
                    "The list of cloud sessions could not be read.",
                )
            })
    }

    async fn known(&self, id: &str) -> Answer<(Arc<SessionBook>, SessionRow)> {
        let book = self.book().await?;
        let row = book.get(id).ok_or_else(|| CommandError {
            code: AgentSurfaceErrorCode::NotFound,
            ..precondition("session_not_found", "There is no such cloud session here.")
        })?;
        Ok((book, row))
    }

    /// How this account reaches its provider's cloud.
    fn way(call: &CloudCall<'_>, driver: &Driver, account: &str) -> Way {
        let mut way = Way {
            can: driver.capabilities(),
            ..Way::default()
        };
        if !driver.asks_account() {
            return way;
        }
        match call.accounts.target(account) {
            Ok(target) => {
                way.lacks = driver.missing(&target);
                way.can = driver.capabilities_of(&target).or(way.can);
                way.instead = driver.instead(&target);
                way.target = Some(target);
            }
            Err(_) => {
                way.lacks = Some("cannot be used, because its program or folder is not set up.")
            }
        }
        way
    }

    /// The account a start that names none gets.
    fn default_account(call: &CloudCall<'_>, driver: &Driver) -> Answer<String> {
        let rule = driver.credential_rule();
        let chosen = call.accounts.select(&rule).map_err(account_refused)?;
        let Some(lacks) = Self::way(call, driver, &chosen).lacks else {
            return Ok(chosen);
        };
        (call.accounts.accounts(&rule).into_iter())
            .filter(|row| row.takes_work())
            .map(|row| row.instance_id)
            .find(|id| Self::way(call, driver, id).lacks.is_none())
            .ok_or_else(|| credential_missing(&chosen, lacks))
    }

    fn account(
        &self,
        call: &CloudCall<'_>,
        driver: &Driver,
        named: Option<&ProviderInstanceId>,
    ) -> Answer<String> {
        let rule = driver.credential_rule();
        if let Some(id) = named {
            call.accounts
                .check(&rule, id.as_str())
                .map_err(account_refused)?;
            if let Some(lacks) = Self::way(call, driver, id.as_str()).lacks {
                return Err(credential_missing(id.as_str(), lacks));
            }
            return Ok(id.as_str().to_owned());
        }
        if call.accounts.accounts(&rule).is_empty() {
            return Err(precondition(
                "connect",
                "No account of this provider is connected on this machine.",
            ));
        }
        Self::default_account(call, driver)
    }

    fn driver_call<'a>(
        call: &CloudCall<'a>,
        driver: &Driver,
        account: &str,
        wake: CloudWakePolicy,
        deadline: Instant,
    ) -> Result<DriverCall<'a>, DriverError> {
        let target = call
            .accounts
            .target(account)
            .map_err(DriverError::Refused)?;
        let provider = driver.provider();
        Ok(DriverCall::new(
            provider,
            account,
            target,
            call.accounts,
            wake,
            deadline,
        ))
    }

    fn overview(&self, call: &CloudCall<'_>) -> Vec<CloudAgentProviderOverview> {
        let overview = |driver: &Driver| {
            let rule = driver.credential_rule();
            let capabilities = driver.capabilities();
            let accounts = call.accounts.accounts(&rule).into_iter();
            CloudAgentProviderOverview {
                provider_id: driver.provider().into(),
                available: capabilities.is_some(),
                accounts: accounts
                    .map(|row| {
                        let mut way = Self::way(call, driver, &row.instance_id);
                        if let Some(can) = &mut way.can {
                            let slot = Self::slot(call, driver, &row.instance_id);
                            let generation = row.health.credential_generation;
                            let known = KnownModels {
                                cloud: self.preflight.models(&slot, generation),
                                program: call.accounts.models(&row.instance_id),
                            };
                            let models = driver.models_of(way.target.as_ref(), known);
                            if !models.is_empty() {
                                can.models = models;
                            }
                        }
                        CloudAgentAccountAccess {
                            state: match (
                                row.has_credential && way.lacks.is_none(),
                                row.takes_work(),
                            ) {
                                (false, _) => CloudAgentAccountState::CredentialMissing,
                                (true, true) => CloudAgentAccountState::Ready,
                                (true, false) => CloudAgentAccountState::Closed,
                            },
                            capabilities: way.can.filter(|can| Some(can) != capabilities.as_ref()),
                            provider_instance_id: ProviderInstanceId::new(row.instance_id),
                            display_name: row.display_name,
                            health: Some(row.health),
                        }
                    })
                    .collect(),
                selected_instance_id: (Self::default_account(call, driver).ok())
                    .map(ProviderInstanceId::new),
                capabilities,
            }
        };
        self.drivers.iter().map(overview).collect()
    }

    fn slot(call: &CloudCall<'_>, driver: &Driver, account: &str) -> SlotKey {
        SlotKey {
            holder: (call.holder.as_ref()).map_or_else(String::new, |m| m.node_id.clone()),
            provider: driver.provider(),
            account: account.to_owned(),
        }
    }

    /// The sign-in of an account now.
    fn generation(call: &CloudCall<'_>, driver: &Driver, account: &str) -> Option<u64> {
        let rows = call.accounts.accounts(&driver.credential_rule());
        rows.into_iter()
            .find(|row| row.instance_id == account)
            .and_then(|row| row.health.credential_generation)
    }

    /// To be taken before the account's target, which holds its credential.
    fn mark(&self, call: &CloudCall<'_>, driver: &Driver, account: &str) -> Mark {
        let generation = Self::generation(call, driver, account);
        self.preflight
            .mark(&Self::slot(call, driver, account), generation)
    }

    /// Keeps the models the provider named during a call that began at mark. Another sign-in may have others.
    fn learn(
        &self,
        call: &CloudCall<'_>,
        driver: &Driver,
        driver_call: &DriverCall<'_>,
        mark: Mark,
        redactor: &Redactor,
    ) {
        let models = redactor.value(&driver_call.learned_models());
        let slot = Self::slot(call, driver, &driver_call.account_id);
        self.preflight
            .learn(&slot, mark, models.unwrap_or_default());
    }

    /// What one account reaches, from the cache or its provider. Never fails: what is not known is unverified.
    async fn reach(
        &self,
        call: &CloudCall<'_>,
        driver: &Driver,
        account: &str,
        repos: &[Repository],
        refresh: bool,
        deadline: Instant,
    ) -> Checked {
        let generation = || Self::generation(call, driver, account);
        let probe = |asked: Vec<Repository>| async move {
            let wake = CloudWakePolicy::ReadOnlyCached;
            let mark = self.mark(call, driver, account);
            let driver_call = Self::driver_call(call, driver, account, wake, deadline)?;
            let step = driver.probe_repos(&driver_call, &asked);
            let (result, redactor) = driven(&driver_call, call, step).await;
            self.learn(call, driver, &driver_call, mark, &redactor);
            if let Err(error) = &result {
                tracing::warn!(
                    provider = wire(driver.provider()),
                    ?error,
                    "repository check failed"
                );
            }
            let clean = |probed: ProbedRepo| ProbedRepo {
                action_url: (probed.action_url)
                    .map(|url| redactor.text(&url))
                    .and_then(|url| urls::install_page(driver.provider(), &url).ok()),
                ..probed
            };
            result.map(|answers| answers.into_iter().map(clean).collect())
        };
        let key = Self::slot(call, driver, account);
        self.preflight
            .check(&key, repos, refresh, deadline, generation, probe)
            .await
    }

    async fn check_repos(
        &self,
        call: &CloudCall<'_>,
        input: &CloudAgentPreflightRequest,
    ) -> Answer<CloudAgentRepoPreflight> {
        let deadline = Instant::now() + self.time;
        let (driver, _) = self.driver(input.provider_id)?;
        let account = self.account(call, driver, input.provider_instance_id.as_ref())?;
        let targets: Vec<Target> = input.repos.iter().map(repos::read).collect();
        let mut wanted: Vec<Repository> = Vec::new();
        for target in &targets {
            if let Target::Github(repo) = target
                && !wanted.contains(repo)
            {
                wanted.push(repo.clone());
            }
        }
        let checked = self
            .reach(call, driver, &account, &wanted, input.refresh, deadline)
            .await;
        let result = |target: &Target| {
            let plain = |access| CloudAgentRepoResult {
                repository: None,
                branch: None,
                access,
                access_basis: None,
                visibility: CloudAgentRepoVisibility::Unverified,
                action_url: None,
            };
            match target {
                Target::NoRemote => plain(CloudAgentRepoAccess::ScratchOnly),
                Target::OtherRemote => plain(CloudAgentRepoAccess::NoGithubRemote),
                Target::Github(repo) => {
                    let probed = (wanted.iter().position(|known| known == repo))
                        .and_then(|at| checked.repos.get(at));
                    CloudAgentRepoResult {
                        repository: Some(repo.key()),
                        branch: repo.branch.clone(),
                        access: probed.map_or(CloudAgentRepoAccess::UnknownUnverified, |p| {
                            p.access.clone()
                        }),
                        access_basis: probed.and_then(|p| p.basis.clone()),
                        visibility: probed.map_or(CloudAgentRepoVisibility::Unverified, |p| {
                            p.visibility.clone()
                        }),
                        action_url: probed.and_then(|p| p.action_url.clone()),
                    }
                }
            }
        };
        let results: Vec<CloudAgentRepoResult> = targets.iter().map(result).collect();
        let reaches_all =
            (checked.repos.iter()).all(|probed| probed.access == CloudAgentRepoAccess::Accessible);
        let suggested_alternatives =
            if !wanted.is_empty() && (input.include_alternatives || !reaches_all) {
                self.alternatives(call, driver, &account, &wanted, deadline)
                    .await
            } else {
                Vec::new()
            };
        let basis = results.first().and_then(|first| first.access_basis.clone());
        let same_basis = (results.iter()).all(|result| {
            result.access == CloudAgentRepoAccess::Accessible && result.access_basis == basis
        });
        let all_are = |visibility| results.iter().all(|r| r.visibility == visibility);
        Ok(CloudAgentRepoPreflight {
            provider_id: input.provider_id.into(),
            provider_instance_id: ProviderInstanceId::new(account),
            holder_host: call.holder.clone(),
            access_basis: basis.filter(|_| same_basis),
            repo_visibility: if all_are(CloudAgentRepoVisibility::Public) {
                CloudAgentRepoVisibility::Public
            } else if (results.iter()).any(|r| r.visibility == CloudAgentRepoVisibility::Private) {
                CloudAgentRepoVisibility::Private
            } else {
                CloudAgentRepoVisibility::Unverified
            },
            target_remote: results.first().and_then(|first| first.repository.clone()),
            repo_results: results,
            suggested_alternatives,
            checked_at: time(checked.at),
            cached: checked.cached,
            retry_at: checked.wait.map(after),
        })
    }

    /// The provider's other open accounts that reach at least one of the repositories.
    async fn alternatives(
        &self,
        call: &CloudCall<'_>,
        driver: &Driver,
        account: &str,
        repos: &[Repository],
        deadline: Instant,
    ) -> Vec<CloudAgentAlternative> {
        let rows = call.accounts.accounts(&driver.credential_rule());
        let siblings: Vec<String> = (rows.into_iter())
            .filter(|row| row.takes_work() && row.instance_id != account)
            .map(|row| row.instance_id)
            .filter(|id| Self::way(call, driver, id).lacks.is_none())
            .take(MAX_SIBLINGS)
            .collect();
        let checks = siblings.iter().map(|sibling| async move {
            let checked = self
                .reach(call, driver, sibling, repos, false, deadline)
                .await;
            let missing: Vec<String> = (repos.iter().zip(&checked.repos))
                .filter(|(_, probed)| probed.access != CloudAgentRepoAccess::Accessible)
                .map(|(repo, _)| repo.key())
                .collect();
            (missing.len() < repos.len()).then(|| CloudAgentAlternative {
                provider_id: driver.provider().into(),
                provider_instance_id: ProviderInstanceId::new(sibling.clone()),
                covers_all: missing.is_empty(),
                missing_repos: missing,
            })
        });
        join_all(checks).await.into_iter().flatten().collect()
    }

    /// After a 401 or 403, what was known about the account's repositories no longer holds.
    fn note(&self, driver: &Driver, account: &str, error: &DriverError) {
        if matches!(error, DriverError::AccessRefused(_)) {
            self.preflight.invalidate(
                CloudAgentInvalidateReasonKnown::AccessRefused,
                Some(driver.provider()),
                Some(account),
            );
        }
    }

    async fn spawn(
        &self,
        call: &CloudCall<'_>,
        input: &CloudAgentSpawnRequest,
    ) -> Answer<SessionRow> {
        let deadline = Instant::now() + self.time;
        let (driver, can) = self.driver(input.provider_id)?;
        if input.max_cost_cents.is_some() && !can.spending_limit {
            return Err(precondition(
                "not_supported",
                "The provider takes no cost limit, so nothing was started.",
            ));
        }
        let mut wanted = Vec::new();
        for target in &input.repos {
            let Target::Github(repo) = repos::read(target) else {
                return Err(precondition(
                    "no_github_remote",
                    "Cloud agents work on GitHub repositories. This folder has no GitHub remote.",
                ));
            };
            wanted.push(repo);
        }
        let account = self.account(call, driver, input.provider_instance_id.as_ref())?;
        let wake = CloudWakePolicy::AllowWake;
        let mark = self.mark(call, driver, &account);
        let mut driver_call = Self::driver_call(call, driver, &account, wake, deadline)
            .map_err(|error| driver_error(error, None))?;
        let book = self.book().await?;
        let id = uuid::Uuid::new_v4().to_string();
        let turn = (self.turns.enter(&id, false).await).ok_or_else(busy)?;
        let now = time(Utc::now());
        let stored = Redactor::new(call.accounts.stored_secrets(), Vec::new());
        let first = wanted.first();
        let row = SessionRow {
            state: CloudAgentSessionState {
                id: id.clone(),
                provider_id: input.provider_id.into(),
                provider_instance_id: ProviderInstanceId::new(account.clone()),
                session_id: None,
                lifecycle: CloudAgentLifecycle::Submitting,
                active_run_id: None,
                url: urls::home_page(input.provider_id).map(str::to_owned),
                title: input.title.as_deref().map(|title| stored.text(title)),
                repository: first.map(Repository::key),
                branch: first.and_then(|repo| repo.branch.clone()),
                pull_request_url: None,
                keep_awake: None,
                spent_cents: None,
                // Set once the provider took it.
                max_cost_cents: None,
                resources: None,
                message: None,
                message_is_note: None,
                model: input.model.as_deref().map(|model| stored.text(model)),
                effort: input.effort.as_deref().map(|effort| stored.text(effort)),
                last_prompt_at: Some(now.clone()),
                completed_at: None,
                diff_stats: None,
                created_at: now.clone(),
                updated_at: now,
            },
            stream_position: None,
            answered_step: 0,
        };
        let unanswered = book.add(row).await.map_err(|error| {
            tracing::error!(%error, "the list of cloud sessions could not be saved");
            command_error(
                Reason::Internal,
                "The list of cloud sessions could not be saved, so nothing was started.",
            )
        })?;
        book.tell(&id, vec![Note::Prompt(stored.text(&input.prompt))])
            .await;
        driver_call.record = Some(SessionRecord::new(
            Arc::clone(&book),
            id.clone(),
            input.provider_id,
            Arc::new(stored),
            turn,
            None,
        ));
        let step = driver.spawn(&driver_call, input, &wanted);
        let (result, redactor) = driven(&driver_call, call, step).await;
        self.learn(call, driver, &driver_call, mark, &redactor);
        let result = result.and_then(|update| {
            let named = update.session_id.as_deref().is_some_and(plain_id);
            // Without its id the session can never be read or stopped from here.
            (redactor.value(&update).filter(|_| named)).ok_or_else(|| {
                DriverError::Unconfirmed("The provider's answer names no session.".into())
            })
        });
        match result {
            Ok(update) => {
                let mut notes = Vec::new();
                let row = book.update(&id, |row| {
                    if row.state.lifecycle == CloudAgentLifecycle::Submitting {
                        row.state.lifecycle = CloudAgentLifecycle::Booting;
                    }
                    let record = driver_call.record.as_ref();
                    notes = apply_answer(row, record, input.provider_id, update);
                });
                let row = row.await;
                unanswered.answered();
                book.tell(&id, notes).await;
                row.ok_or_else(|| command_error(Reason::Internal, "The session's row is gone."))
            }
            // The guard marks the row.
            Err(error @ DriverError::Unconfirmed(_)) => Err(driver_error(error, Some(&id))),
            Err(error) => {
                unanswered.answered();
                book.remove(&id).await;
                self.note(driver, &account, &error);
                Err(driver_error(error, None))
            }
        }
    }

    /// Asks the provider about a session or acts on it, and keeps what it says.
    async fn session_step(
        &self,
        call: &CloudCall<'_>,
        id: &str,
        control: Option<&CloudAgentControl>,
    ) -> Answer<SessionRow> {
        let deadline = Instant::now() + self.time;
        let (book, mut known) = self.known(id).await?;
        let provider = Option::<CloudAgentProviderIdKnown>::from(known.state.provider_id.clone())
            .ok_or_else(not_available)?;
        let (driver, can) = self.driver(provider)?;
        // Refused before its turn, so a step the provider does not know ends no other step and waits for none.
        let holder = known.state.provider_instance_id.as_str().to_owned();
        let way = Self::way(call, driver, &holder);
        let (can, instead) = (way.can.unwrap_or(can), way.instead);
        let at_once = |c: &&CloudAgentControl| {
            ends_work(c) || matches!(c, CloudAgentControl::Send { .. }) && can.send == Some(false)
        };
        if let Some(refusal) =
            (control.filter(at_once)).and_then(|c| control_refusal(&can, instead, &known.state, c))
        {
            return Err(refusal);
        }
        let turn = match control {
            None => None,
            Some(control) => {
                let turn = self.turns.enter(id, ends_work(control)).await;
                known = self.known(id).await?.1;
                Some(turn.ok_or_else(busy)?)
            }
        };
        if known.state.session_id.is_none() {
            return match control {
                None => Ok(known),
                Some(_) => Err(precondition(
                    "session_unconfirmed",
                    "The provider has not confirmed this session. Look for it on the provider's page.",
                )),
            };
        }
        if let Some(refusal) = control.and_then(|c| control_refusal(&can, instead, &known.state, c))
        {
            return Err(refusal);
        }
        // A pause ends new work only. This session costs money until a person can stop it.
        let account = holder;
        (call
            .accounts
            .check_session(&driver.credential_rule(), &account))
        .map_err(account_refused)?;
        if control.is_some_and(adds_cost) {
            (call.accounts.check_cost(&account)).map_err(account_refused)?;
        }
        let number = book.next_step();
        let wake = control.map_or(CloudWakePolicy::ReadOnlyCached, wake_policy);
        let mut driver_call = Self::driver_call(call, driver, &account, wake, deadline)
            .map_err(|error| driver_error(error, None))?;
        driver_call.record = turn.map(|turn| {
            let redactor = Redactor::new(call.accounts.stored_secrets(), Vec::new());
            let book = Arc::clone(&book);
            let prompt = match control {
                Some(CloudAgentControl::Send { text, .. }) => Some(redactor.text(text)),
                _ => None,
            };
            SessionRecord::new(
                book,
                id.to_owned(),
                provider,
                Arc::new(redactor),
                turn,
                prompt,
            )
        });
        let step = async {
            match control {
                None => driver.read_session(&driver_call, &known).await,
                Some(control) => driver.control(&driver_call, &known, control).await,
            }
        };
        let (result, redactor) = driven(&driver_call, call, step).await;
        let update = match result {
            // A read of a sleeping machine answers what is known.
            Err(DriverError::WouldWake) if control.is_none() => return Ok(known),
            Err(DriverError::Unconfirmed(message)) if control.is_none() => {
                return Err(unread(message));
            }
            Err(error) => {
                self.note(driver, &account, &error);
                return Err(driver_error(error, control.map(|_| id)));
            }
            Ok(update) => redactor.value(&update).ok_or_else(|| {
                let lost = "The provider's answer could not be read.".to_owned();
                match control {
                    Some(_) => driver_error(DriverError::Unconfirmed(lost), Some(id)),
                    None => unread(lost),
                }
            })?,
        };
        let sent = matches!(control, Some(CloudAgentControl::Send { .. }));
        let prompt = driver_call.record.as_ref().and_then(SessionRecord::prompt);
        let mut notes: Vec<Note> = prompt.into_iter().collect();
        let row = book.update(id, |row| {
            if sent {
                row.state.last_prompt_at = Some(time(Utc::now()));
            }
            // An answer that comes after a later step's does not undo it.
            let latest = match control {
                Some(_) => row.answered_step < number,
                None => *row == known,
            };
            if latest {
                let record = driver_call.record.as_ref();
                notes.extend(apply_answer(row, record, provider, update));
                row.answered_step = if control.is_some() {
                    number
                } else {
                    row.answered_step
                };
            }
        });
        let row = row.await;
        book.tell(id, notes).await;
        row.ok_or_else(|| command_error(Reason::Internal, "The session's row is gone."))
    }

    async fn step(
        &self,
        call: CloudCall<'_>,
        request: &CloudAgentRequest,
    ) -> Answer<CloudAgentResult> {
        let row = match request {
            CloudAgentRequest::Overview {} => {
                let providers = self.overview(&call);
                return Ok(CloudAgentResult::Overview { providers });
            }
            CloudAgentRequest::Preflight { input } => {
                let preflight = Box::new(self.check_repos(&call, input).await?);
                return Ok(CloudAgentResult::Preflight { preflight });
            }
            CloudAgentRequest::InvalidatePreflight {
                reason,
                provider_id,
                provider_instance_id,
            } => {
                let account = provider_instance_id
                    .as_ref()
                    .map(ProviderInstanceId::as_str);
                let accounts = self.preflight.invalidate(*reason, *provider_id, account);
                return Ok(CloudAgentResult::PreflightInvalidated { accounts });
            }
            CloudAgentRequest::Sessions { limit, cursor } => {
                let limit = limit.unwrap_or(PAGE) as usize;
                let page = self.book().await?.page(cursor.as_deref(), limit);
                let (sessions, next_cursor) = page.ok_or_else(|| {
                    command_error(
                        Reason::InvalidParams,
                        "This page is out of date. Start again.",
                    )
                })?;
                return Ok(CloudAgentResult::Sessions {
                    sessions,
                    next_cursor,
                });
            }
            CloudAgentRequest::Session { id, refresh: false } => self.known(id).await?.1,
            CloudAgentRequest::Session { id, refresh: true } => {
                self.session_step(&call, id, None).await?
            }
            CloudAgentRequest::Spawn { input } => self.spawn(&call, input).await?,
            CloudAgentRequest::Control { id, control } => {
                self.session_step(&call, id, Some(control)).await?
            }
        };
        let mut session = Box::new(row.state);
        settle_run(&mut session);
        let timeline = self.book().await?.conversation(&session.id).await;
        Ok(CloudAgentResult::Session { session, timeline })
    }
}

#[async_trait]
impl CloudRuntimePort for CloudRuntimeDispatch {
    fn ready(&self) -> bool {
        self.drivers.iter().any(|d| d.capabilities().is_some())
    }

    async fn run(
        &self,
        call: CloudCall<'_>,
        request: &CloudAgentRequest,
    ) -> Result<CloudAgentResult, CommandError> {
        self.step(call, request).await
    }
}
