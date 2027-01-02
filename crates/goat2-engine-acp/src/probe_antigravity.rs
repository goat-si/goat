//! Antigravity status, lifted from GOAT v1 (goat-si/goat 916b5ccc1b2):
//! - `apps/server/src/provider/AntigravityProvider.ts:49-58,182-196,234-271,388-475`
//!   (`checkAntigravityProvider`, messages, `isMissingInstallation`)
//! - `apps/server/src/provider/Drivers/AntigravityDriver.ts:661-726` (the probe resolves the runtime
//!   without spawning it: the agent is a one-file bundle that unpacks about 1 GB per launch)
//! - `apps/server/src/provider/antigravityAuthSupport.ts:112-144` (labels and settings issues)
//! - `apps/server/src/provider/AntigravityInstallation.ts:272-308` (resolution order and messages)
//! - `apps/server/src/provider/AntigravityProvider.ts:428-466` (`applyCheck`: a found runtime
//!   shows what the sessions showed: ready and signed in with their models, or "Sign in"), with
//!   the session-fed state of [crate::agents::antigravity_account]
//! - `apps/server/src/provider/Drivers/AntigravityDriver.ts:827-875` (`refreshModels`): the probe
//!   itself stays fast and never waits on the runtime; the first time it knows nothing about the
//!   account it starts this catalog check (one disposable session, bounded) in the background,
//!   and the host probes the instance again when the check ends. A probe with
//!   `ProbeOptions::refresh_models` (v1 `refresh_providers {refreshModels: true}`, `ws.ts:2191-2216`)
//!   starts a new check whatever the earlier one found
//! - `apps/server/src/provider/AntigravityInstallation.ts:154-226` (managed releases under GOAT 2's
//!   own data dir)

use std::path::{Path, PathBuf};

use goat2_contracts::{
    ProviderProbeResult, ServerProviderAuth, ServerProviderAuthStatus, ServerProviderState,
};

use super::support::{auth_status, command_environments, resolve_executable, safe_process_cwd};
use super::{ProbeConfig, checked_at_now, effective_command};
use crate::agents::antigravity_account::CatalogCheck;
use crate::engine::AcpEngineFactory;
use crate::flavor::{AuthPolicy, ObservedAccount};

#[path = "probe_antigravity/runtime.rs"]
mod runtime;
pub use runtime::{
    ResolvedRuntime, managed_directory, resolve_antigravity_executable, resolve_antigravity_runtime,
};

/// v1 AntigravityProvider.ts:52-54.
pub const SIGN_IN_MESSAGE: &str = "Sign in with Google to use Antigravity.";
pub const AUTH_UNCHECKED_MESSAGE: &str =
    "Antigravity is installed. Google account access is not checked yet.";
/// v1 AntigravityProvider.ts:51.
pub const HEALTH_CHECK_TIMEOUT_MS: u64 = 90_000;
/// Maximum wait for `agy login --status` during provider probe / post-login verification.
pub const LOGIN_STATUS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// The Antigravity credential settings a probe checks (v1 `AntigravityAuthConfig`); the key itself
/// stays with the host.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AntigravityProbeSettings {
    pub api_key_set: bool,
    pub gcp_project: String,
    pub gcp_location: String,
}

/// v1 `antigravityAuthLabel` (antigravityAuthSupport.ts:116-127).
pub fn antigravity_auth_label(method: &str) -> &'static str {
    crate::agents::antigravity_auth::AntigravityAuthMethod::from_id(method)
        .unwrap_or_default()
        .label()
}

/// v1 `antigravityAuthConfigIssue` (antigravityAuthSupport.ts:129-144).
pub fn antigravity_auth_config_issue(
    method: &str,
    settings: &AntigravityProbeSettings,
) -> Option<&'static str> {
    let auth_method = crate::agents::antigravity_auth::AntigravityAuthMethod::from_id(method)?;
    crate::agents::antigravity_auth::AntigravityAuthConfig {
        auth_method,
        api_key: if settings.api_key_set {
            "set".to_owned()
        } else {
            String::new()
        },
        gcp_project: settings.gcp_project.clone(),
        gcp_location: settings.gcp_location.clone(),
        credential_storage: Default::default(),
    }
    .issue()
}

/// v1 AntigravityInstallation.ts:282-307 and its `wrapFailure` / `completedRelease` details.
const CUSTOM_MISSING: &str = "The custom Antigravity executable is missing or not executable, or it needs a localharness_external sibling. The agy CLI does not.";
const NOT_INSTALLED: &str = "Antigravity CLI (agy) is not installed. Install the agy CLI or set a custom ACP executable path in provider settings. The Antigravity app, IDE, and CLI are separate installations.";
const MANAGED_INCOMPLETE: &str = "The managed Antigravity runtime is incomplete. Reinstall it.";
const UNREADABLE: &str =
    "Could not read the Antigravity installation. Reinstall it or set a custom executable path.";
/// v1 AntigravityInstallationRecords.ts:13.
pub const RELEASE_RECORD: &str = ".install-complete.json";
/// v1 AntigravityDriver.ts:106-107 (`REFRESH_FAILED`).
pub const REFRESH_FAILED: &str =
    "Could not refresh Antigravity models. The previous model list is unchanged.";
/// v1 AntigravityDriver.ts:846-849.
pub const REFRESH_TIMED_OUT: &str =
    "Antigravity model refresh timed out. Try again or check Google sign-in.";
/// v1 AntigravityProvider.ts:263: the row while its first check runs.
pub const CHECKING_MESSAGE: &str = "Checking Antigravity availability.";

/// v1 `refreshModels` (AntigravityDriver.ts:827-875) on the probe's instance: a disposable
/// session, eager sign-in with the configured method as every Antigravity runtime does, within
/// `timeout`. The session's setup reaches the account state through the flavor's
/// `session_started` hook; a sign-in request (the flavor's `sign_in_required`) ends it at once,
/// so it never waits on a browser (the accounts wake it). The session is deleted and the agent
/// stopped. v1 applies `Effect.scoped` and then `Effect.timeoutOrElse("90 seconds")` (:842-853),
/// so its bound covers the whole run, the process scope's close included: here `timeout` covers
/// the start, the session delete and the shutdown, and on expiry the agent's process group is
/// killed, so a hung cleanup cannot keep the check running.
async fn check_catalog(
    factory: AcpEngineFactory,
    spec: goat2_engine_api::SessionSpec,
    timeout: std::time::Duration,
    step_timeout: std::time::Duration,
    started: &mut Option<crate::engine::StartedAcp>,
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + timeout;
    let owner = crate::disposable::DisposableOwner::new();
    let factory = factory.for_disposable(&owner);
    let run = run_catalog_check(
        &factory,
        spec,
        timeout,
        deadline,
        step_timeout,
        &owner,
        started,
    );
    match tokio::time::timeout_at(deadline, run).await {
        Ok(outcome) => outcome,
        Err(_) => {
            // Dropping the run stopped a start in flight (its process group is killed on drop);
            // a started session is killed here.
            if let Some(started) = started {
                started.session.abandon_disposable(&owner);
            }
            Err(REFRESH_TIMED_OUT.to_owned())
        }
    }
}

/// Maximum number of non-default models probed for per-model thinking levels in one catalog check.
const MAX_CATALOG_MODEL_PROBES: usize = 64;
/// Bound for each individual `session/set_config_option` model switch during catalog probing.
const CATALOG_MODEL_PROBE_STEP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// Total budget for the per-model thinking-level loop inside one catalog check (further bounded by
/// remaining check time minus cleanup reserve so slow startup + hung switches never overrun the
/// outer check deadline).
const CATALOG_MODEL_PROBE_TOTAL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(45);
/// Bound for restoring the original default model after probing other models.
const CATALOG_MODEL_RESTORE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
/// Extra cleanup margin beyond restore and `session/delete` for graceful shutdown.
const CATALOG_CLEANUP_MARGIN: std::time::Duration = std::time::Duration::from_secs(2);

/// Probe each non-default model in the open disposable catalog session via
/// `session/set_config_option` to record its authoritative `thought_level` options (or explicit
/// absence) in [crate::agents::antigravity_account::AntigravityAccounts], then restore the
/// original model before cleanup. Bounded, cancellable on sign-out (ignoring spurious wakes from
/// other profiles), and tolerant of per-model errors so one bad model never aborts the catalog.
async fn probe_catalog_model_thinking(
    factory: &AcpEngineFactory,
    session: &crate::engine::AcpSession,
    wake: &tokio::sync::Notify,
    total_timeout: std::time::Duration,
    check_deadline: tokio::time::Instant,
    per_model_timeout: std::time::Duration,
) {
    use crate::agents::antigravity_account::{active_model_slug, catalog_model_probe_plan};
    use crate::flavor::ConfigWrite;

    let Some(accounts) = factory.flavor().antigravity_accounts() else {
        return;
    };
    let profile = factory.flavor().account_profile();
    let signed_out = || {
        matches!(
            factory.flavor().observed_account(),
            Some(ObservedAccount::SignedOut)
        )
    };
    if signed_out() {
        return;
    }
    let setup = session.session_setup();
    let Some(plan) = catalog_model_probe_plan(&setup) else {
        return;
    };
    if plan.candidates.is_empty() {
        return;
    }

    let now = tokio::time::Instant::now();
    let reserve = CATALOG_MODEL_RESTORE_TIMEOUT
        + super::PROBE_SESSION_DELETE_TIMEOUT
        + CATALOG_CLEANUP_MARGIN;
    let probe_deadline = if total_timeout > reserve {
        let remaining_after_reserve = check_deadline
            .saturating_duration_since(now)
            .saturating_sub(reserve);
        now + remaining_after_reserve.min(CATALOG_MODEL_PROBE_TOTAL_TIMEOUT)
    } else {
        check_deadline
    };

    let mut switched = false;
    for slug in plan.candidates.into_iter().take(MAX_CATALOG_MODEL_PROBES) {
        let remaining = probe_deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        let step_timeout = remaining.min(per_model_timeout);
        if signed_out() {
            return;
        }
        switched = true;
        let write = ConfigWrite::new(plan.config_id.clone(), slug.clone());
        let step = tokio::time::timeout(step_timeout, session.set_config_option(&write));
        tokio::pin!(step);
        loop {
            let signed_out_now = wake.notified();
            tokio::pin!(signed_out_now);
            signed_out_now.as_mut().enable();
            if signed_out() {
                return;
            }
            tokio::select! {
                biased;
                () = &mut signed_out_now => {}
                outcome = &mut step => {
                    if let Ok(Ok(())) = outcome {
                        let next_setup = session.session_setup();
                        if active_model_slug(&next_setup.config_options).as_deref()
                            == Some(slug.as_str())
                        {
                            accounts.observe_catalog_thinking(&profile, &next_setup.config_options);
                        }
                    }
                    break;
                }
            }
        }
    }

    // Restore the original default model in case the runtime persists the last selected model.
    if switched
        && !signed_out()
        && let Some(original) = plan.original_model
    {
        let restore = ConfigWrite::new(plan.config_id, original).resend_current();
        let step = tokio::time::timeout(
            CATALOG_MODEL_RESTORE_TIMEOUT,
            session.set_config_option(&restore),
        );
        tokio::pin!(step);
        loop {
            let signed_out_now = wake.notified();
            tokio::pin!(signed_out_now);
            signed_out_now.as_mut().enable();
            if signed_out() {
                return;
            }
            tokio::select! {
                biased;
                () = &mut signed_out_now => {}
                _ = &mut step => break,
            }
        }
    }
}

/// Give the runtime a moment to list its commands, which it does some time after it opened the session:
/// without them the row shows none until a chat starts. Ends early on a sign-out.
async fn wait_for_commands(
    factory: &AcpEngineFactory,
    session: &crate::engine::AcpSession,
    wake: &tokio::sync::Notify,
    check_deadline: tokio::time::Instant,
) {
    let left = check_deadline
        .saturating_duration_since(tokio::time::Instant::now())
        .saturating_sub(super::PROBE_SESSION_DELETE_TIMEOUT + CATALOG_CLEANUP_MARGIN);
    let grace = factory.advertisement_graces.1.min(left);
    let listed = session.wait_for_advertisements(std::time::Duration::ZERO, grace);
    tokio::pin!(listed);
    loop {
        let signed_out_now = wake.notified();
        tokio::pin!(signed_out_now);
        signed_out_now.as_mut().enable();
        if matches!(
            factory.flavor().observed_account(),
            Some(ObservedAccount::SignedOut)
        ) {
            return;
        }
        tokio::select! {
            biased;
            () = &mut signed_out_now => {}
            () = &mut listed => return,
        }
    }
}

/// [check_catalog] without its bound; a started session is kept in `started` for the caller.
async fn run_catalog_check(
    factory: &AcpEngineFactory,
    spec: goat2_engine_api::SessionSpec,
    total_timeout: std::time::Duration,
    check_deadline: tokio::time::Instant,
    per_model_timeout: std::time::Duration,
    owner: &crate::disposable::DisposableOwner,
    started: &mut Option<crate::engine::StartedAcp>,
) -> Result<(), String> {
    let signed_out = || {
        matches!(
            factory.flavor().observed_account(),
            Some(ObservedAccount::SignedOut)
        )
    };
    let start = factory.start_inner(spec);
    tokio::pin!(start);
    let wake = factory
        .flavor()
        .antigravity_accounts()
        .map(|a| a.signed_out_wake())
        .unwrap_or_default();
    loop {
        // Armed before the check below, so a sign-in request in between is not missed.
        let signed_out_now = wake.notified();
        tokio::pin!(signed_out_now);
        signed_out_now.as_mut().enable();
        // Dropping the start stops the agent (its process group is killed on drop).
        if signed_out() {
            return Ok(());
        }
        tokio::select! {
            outcome = &mut start => {
                return match outcome {
                    Ok(acp) => {
                        let acp = started.insert(acp);
                        probe_catalog_model_thinking(
                            factory,
                            &acp.session,
                            &wake,
                            total_timeout,
                            check_deadline,
                            per_model_timeout,
                        )
                        .await;
                        wait_for_commands(factory, &acp.session, &wake, check_deadline).await;
                        let _ = acp
                            .session
                            .delete_session(super::PROBE_SESSION_DELETE_TIMEOUT)
                            .await;
                        acp.session.end_disposable(owner).await;
                        Ok(())
                    }
                    Err(_) if signed_out() => Ok(()),
                    Err(failure) if failure.init.is_none() => Err(
                        goat2_engine_api::cli::node_startup_cause(&failure.error.to_string())
                            .unwrap_or_else(|| REFRESH_FAILED.to_owned())
                    ),
                    Err(_) => Err(REFRESH_FAILED.to_owned()),
                };
            }
            () = &mut signed_out_now => {}
        }
    }
}

/// How a probe claims the profile's catalog check.
#[derive(Clone, Copy)]
enum Claim {
    /// Only when it is due ([crate::agents::antigravity_account::AntigravityAccounts::begin_catalog]).
    Due,
    /// The person asked to reload the models
    /// ([crate::agents::antigravity_account::AntigravityAccounts::request_catalog]).
    Refresh,
}

/// Start the profile's catalog check in the background when `claim` gets it; when it ends the
/// host hears the instance changed and probes it again. False: none started (no runtime, or a
/// refresh queued behind the running check).
fn start_catalog(
    factory: &AcpEngineFactory,
    config: &ProbeConfig,
    runtime: &Path,
    claim: Claim,
) -> bool {
    let Some(accounts) = factory.flavor().antigravity_accounts() else {
        return false;
    };
    if tokio::runtime::Handle::try_current().is_err() {
        return false;
    }
    let profile = factory.flavor().account_profile();
    // No profile (a flavor without a resolved launch): no session runs outside it.
    if profile.as_os_str().is_empty() {
        return false;
    }
    let Some(claim) = (match claim {
        Claim::Due => accounts.begin_catalog(&profile),
        Claim::Refresh => accounts.request_catalog(&profile),
    }) else {
        return false;
    };
    spawn_catalog_checks(
        factory.clone(),
        config.clone(),
        runtime.to_path_buf(),
        claim,
    );
    true
}

/// Run the profile's claimed catalog check in the background, then each run a refresh queued
/// meanwhile ([crate::agents::antigravity_account::AntigravityAccounts::end_catalog]); the host
/// hears the instance changed after each. The caller holds `claim` and a tokio runtime; once a
/// sign-in takes the claim over, the checks stop after the current run. The task holds the claim
/// in a [crate::agents::antigravity_account::CatalogHold], so a task dropped mid-check gives it up.
pub(crate) fn spawn_catalog_checks(
    factory: AcpEngineFactory,
    config: ProbeConfig,
    runtime: PathBuf,
    claim: crate::agents::antigravity_account::CatalogClaim,
) {
    let Some(mut hold) = hold_catalog(&factory, &config, &runtime, claim) else {
        return;
    };
    tokio::spawn(async move {
        // The claim was handed here outside the profiles lock: a sign-in that took the check
        // over since runs its own check, so this run starts no session. One taking it over
        // later stops this run (its agent with it) before the sign-in's run starts.
        if !hold.start_run().await {
            return;
        }
        let outcome = tokio::select! {
            biased;
            () = hold.superseded() => return,
            outcome = catalog_check(&factory, &config, &runtime) => outcome,
        };
        hold.end(outcome);
        if let Some(accounts) = factory.flavor().antigravity_accounts() {
            accounts.notify(&instance_of(&factory, &config));
        }
    });
}

/// Hold `claim` for a task running the profile's check with `runtime`; a refresh queued behind
/// it runs as a new background check ([spawn_catalog_checks]). None: not an Antigravity flavor.
pub(crate) fn hold_catalog(
    factory: &AcpEngineFactory,
    config: &ProbeConfig,
    runtime: &Path,
    claim: crate::agents::antigravity_account::CatalogClaim,
) -> Option<crate::agents::antigravity_account::CatalogHold> {
    let accounts = factory.flavor().antigravity_accounts()?;
    let (next, next_config, next_runtime) = (factory.clone(), config.clone(), runtime.to_owned());
    Some(accounts.hold(
        factory.flavor().account_profile(),
        instance_of(factory, config),
        claim,
        Box::new(move |claim| {
            spawn_catalog_checks(
                next.clone(),
                next_config.clone(),
                next_runtime.clone(),
                claim,
            );
        }),
    ))
}

/// The instance a probe or sign-in is for (the driver's default instance without one).
pub(crate) fn instance_of(factory: &AcpEngineFactory, config: &ProbeConfig) -> String {
    config
        .instance_id
        .clone()
        .unwrap_or_else(|| factory.flavor().driver().to_owned())
}

/// v1 `refreshModels` for the probe's instance with `runtime`: a disposable session in a folder
/// of the profile's own, reused (v1 makes a scoped temp folder; GOAT 2 keeps probe output in fixed
/// folders), bounded by v1's 90 seconds (AntigravityDriver.ts:844), which
/// `GOAT_ANTIGRAVITY_PROBE_TIMEOUT_MS` can raise (v1 resolveProviderProbeTimeoutMs).
pub(crate) async fn catalog_check(
    factory: &AcpEngineFactory,
    config: &ProbeConfig,
    runtime: &Path,
) -> Result<(), String> {
    let env: std::collections::BTreeMap<String, String> = config
        .launch
        .iter()
        .flat_map(|launch| launch.env.iter())
        .map(|(k, v)| (k.clone(), v.clone()))
        .chain(std::env::vars().filter(|(k, _)| k.starts_with("GOAT_ANTIGRAVITY_")))
        .collect();
    let timeout = super::support::resolve_provider_probe_timeout(
        "antigravity",
        HEALTH_CHECK_TIMEOUT_MS,
        &env,
    );
    catalog_check_within(factory, config, runtime, timeout).await
}

/// [catalog_check] bounded by `timeout` (tests pass a short one).
#[doc(hidden)]
pub async fn catalog_check_within(
    factory: &AcpEngineFactory,
    config: &ProbeConfig,
    runtime: &Path,
    timeout: std::time::Duration,
) -> Result<(), String> {
    catalog_check_keeping(factory, config, runtime, timeout, &mut None).await
}

/// [catalog_check_within] that leaves a started session in `kept` for the caller to drop (a
/// test keeps it past the bound, so only the kill at the bound can end the agent).
#[doc(hidden)]
pub async fn catalog_check_keeping(
    factory: &AcpEngineFactory,
    config: &ProbeConfig,
    runtime: &Path,
    timeout: std::time::Duration,
    kept: &mut Option<crate::engine::StartedAcp>,
) -> Result<(), String> {
    catalog_check_with_step_timeout(
        factory,
        config,
        runtime,
        timeout,
        CATALOG_MODEL_PROBE_STEP_TIMEOUT,
        kept,
    )
    .await
}

/// [catalog_check_keeping] with an explicit per-model probe step timeout (tests pass a shorter
/// one to exercise single-step timeout recovery deterministically).
#[doc(hidden)]
pub async fn catalog_check_with_step_timeout(
    factory: &AcpEngineFactory,
    config: &ProbeConfig,
    runtime: &Path,
    timeout: std::time::Duration,
    step_timeout: std::time::Duration,
    kept: &mut Option<crate::engine::StartedAcp>,
) -> Result<(), String> {
    let profile = factory.flavor().account_profile();
    let cwd = profile.join("antigravity-acp").join("catalog-check");
    if profile.as_os_str().is_empty() || std::fs::create_dir_all(&cwd).is_err() {
        return Err(REFRESH_FAILED.to_owned());
    }
    let mut launch = config.launch.clone().unwrap_or_default();
    launch.binary = Some(runtime.to_path_buf());
    let mut spec = super::probe_spec(&cwd, Some(launch));
    spec.engine.provider_instance_id =
        goat2_contracts::ProviderInstanceId::new(instance_of(factory, config));
    check_catalog(
        factory.suppressing_instance_notifications(),
        spec,
        timeout,
        step_timeout,
        kept,
    )
    .await
}

/// Why [runtime_and_command] found no runtime.
pub(crate) enum RuntimeError {
    /// The flavor could not build its command (v1 "could not complete its local health check").
    Launch(goat2_engine_api::EngineError),
    /// v1's resolve detail.
    Resolve(&'static str),
}

/// The runtime the probe, the catalog check and the sign-in use, and the flavor's command for it
/// (the instance launch applied), resolved now with the command's environment.
pub(crate) fn runtime_and_command(
    factory: &AcpEngineFactory,
    config: &ProbeConfig,
) -> Result<(ResolvedRuntime, crate::flavor::LaunchCommand), RuntimeError> {
    let cwd = config
        .cwd
        .clone()
        .or_else(safe_process_cwd)
        .unwrap_or_else(|| PathBuf::from("."));
    let command = effective_command(factory, config, &cwd).map_err(RuntimeError::Launch)?;
    let (_, env) = command_environments(&command);
    let custom = config.launch.as_ref().and_then(|l| l.binary.as_deref());
    let runtime = resolve_antigravity_runtime(
        custom,
        &command.program,
        &env,
        config.antigravity_managed.as_deref(),
    )
    .map_err(RuntimeError::Resolve)?;
    Ok((runtime, command))
}

/// The runtime of [runtime_and_command], without the command. Building that asks every agy for its version.
pub(crate) fn first_program(config: &ProbeConfig) -> Option<PathBuf> {
    let launch = config.launch.as_ref();
    let mut env = super::support::instance_environment([]);
    for (name, value) in launch.iter().flat_map(|launch| &launch.env) {
        super::support::set_env(&mut env, name.clone(), value.clone());
    }
    let found = resolve_antigravity_runtime(
        launch.and_then(|launch| launch.binary.as_deref()),
        Path::new(crate::agents::antigravity::RUNTIME_PROGRAM),
        &env,
        config.antigravity_managed.as_deref(),
    );
    found.ok().map(|runtime| runtime.executable)
}

/// Preflight only competing agy CLIs. Never start the standalone ACP
/// bundle to ask for a version, or turn a configured path into a PATH search.
pub(crate) async fn select_cli(
    runtime: &mut ResolvedRuntime,
    command: &crate::flavor::LaunchCommand,
    config: &mut ProbeConfig,
    timeout: std::time::Duration,
    is_check: bool,
) -> Result<(), String> {
    if runtime.managed
        || command.program.file_name() != Some(command.program.as_os_str())
        || crate::agents::antigravity::AntigravityInstallation::external(runtime.executable.clone())
            .harness_path
            .is_some()
    {
        return Ok(());
    }
    let program = if command.program == Path::new(crate::agents::antigravity::RUNTIME_PROGRAM) {
        Path::new("agy")
    } else {
        &command.program
    };
    let (_, env) = command_environments(command);
    // The installation resolver can also find agy in a vendor folder
    // outside PATH. Keep that path when there are no PATH candidates.
    if super::support::cli_candidates(program, &env)
        .next()
        .is_some()
    {
        let copies = super::support::cli_candidates(program, &env);
        let copies: Vec<PathBuf> = if is_check {
            goat2_engine_api::macos_asks::for_a_check(copies).collect()
        } else {
            copies.collect()
        };
        let selected =
            super::support::select_for_action(copies, &env, &config.sensitive_env, timeout).await?;
        if selected.is_absolute() {
            runtime.executable = selected;
        }
    }
    // Hold this choice through login verification, catalog and usage, even
    // when an earlier shim becomes runnable again during the same operation.
    config.launch.get_or_insert_with(Default::default).binary = Some(runtime.executable.clone());
    Ok(())
}

/// Pin an automatic choice before the first account check. A failed
/// preflight returns the error row and suppresses both login and catalog.
pub(super) async fn prepare_probe(
    factory: &AcpEngineFactory,
    config: &mut ProbeConfig,
) -> Option<ProviderProbeResult> {
    if config.enabled
        && let Ok((mut runtime, command)) = runtime_and_command(factory, config)
        && let Err(message) =
            select_cli(&mut runtime, &command, config, LOGIN_STATUS_TIMEOUT, true).await
    {
        return Some(check_provider(
            factory,
            config,
            &Default::default(),
            Some(message),
        ));
    }
    None
}

/// Query `agy [cli_scope_args] login --status` to observe the active Google account identity
/// (email/plan) and detect external `agy login` / `agy logout` transitions without spawning a full
/// ACP runtime. Returns `true` when the observed identity or signed-in state changed.
pub async fn probe_antigravity_login_status(
    factory: &AcpEngineFactory,
    config: &ProbeConfig,
    timeout: std::time::Duration,
) -> bool {
    if !config.enabled {
        return false;
    }
    let method = match factory.flavor().auth_policy() {
        AuthPolicy::Eager { method_id } => method_id,
        AuthPolicy::OnRequired { method_id } => {
            method_id.unwrap_or_else(|| "oauth-personal".into())
        }
    };
    if !matches!(method.as_str(), "oauth-personal" | "oauth-business") {
        return false;
    }
    let Some(accounts) = factory.flavor().antigravity_accounts() else {
        return false;
    };
    let profile = factory.flavor().account_profile();
    if profile.as_os_str().is_empty() {
        return false;
    }
    let Ok((runtime, command)) = runtime_and_command(factory, config) else {
        return false;
    };
    if runtime.managed
        || crate::agents::antigravity::AntigravityInstallation::external(runtime.executable.clone())
            .harness_path
            .is_some()
    {
        return false;
    }
    let storage = factory.flavor().antigravity_credential_storage();
    let (_, mut env) = super::support::command_environments(&command);
    if storage == crate::agents::antigravity_auth::AntigravityCredentialStorage::SystemCli {
        env.remove("GEMINI_HOME");
    } else {
        env.insert(
            "AGY_CLI_FORCE_FILE_TOKEN_STORAGE".to_owned(),
            "1".to_owned(),
        );
        env.insert("AGY_ACP_FORCE_FILE_STORAGE".to_owned(), "1".to_owned());
        env.insert("GEMINI_HOME".to_owned(), profile.display().to_string());
    }
    let mut args =
        crate::agents::antigravity_auth::cli_scope_args(Some(profile.as_path()), storage);
    args.push("login".to_owned());
    args.push("--status".to_owned());
    let cwd = profile.is_dir().then_some(profile.as_path());
    let Ok(Some(result)) =
        super::support::spawn_and_collect(&runtime.executable, &args, &env, cwd, timeout).await
    else {
        return false;
    };
    let combined = format!("{}\n{}", result.stdout, result.stderr);
    if result.code == 0 {
        if let Some(status) = crate::agents::antigravity_auth::parse_login_status_output(&combined)
        {
            return accounts.observe_cli_login_status(&profile, status);
        }
        return false;
    }
    let lower = combined.to_ascii_lowercase();
    let signed_out = lower.contains("not signed in") || lower.contains("not logged in");
    if signed_out {
        let was_signed_out = matches!(
            accounts.observed(&profile),
            Some(ObservedAccount::SignedOut)
        );
        if !was_signed_out {
            accounts.sign_in_required(&profile);
            return true;
        }
    }
    false
}

/// v1 `checkAntigravityProvider` (AntigravityProvider.ts:388-475) and `applyCheck` (:428-466).
/// The probe itself resolves the runtime and never starts it; what it shows about the account
/// and models comes from the sessions of this profile (threads, or the catalog check this probe
/// starts in the background the first time, v1 `refreshModels`): ready with their models, "Sign
/// in" after a sign-in request, "Checking" while the catalog check runs, its failure after.
pub fn check_antigravity_provider(
    factory: &AcpEngineFactory,
    config: &ProbeConfig,
) -> ProviderProbeResult {
    check_antigravity_provider_with(factory, config, &goat2_engine_api::ProbeOptions::default())
}

/// [check_antigravity_provider] with the probe's options: with
/// [goat2_engine_api::ProbeOptions::refresh_models] the probe starts a new catalog check even if
/// one finished, failed moments ago or found the account signed out (v1 runs `refreshModels` on
/// each such refresh of an enabled, installed instance, ws.ts:2191-2216 and
/// AntigravityDriver.ts:827-875), or queues one behind a running check. It still answers at once
/// with the current row; the check's result reaches the host as any background check's does.
pub fn check_antigravity_provider_with(
    factory: &AcpEngineFactory,
    config: &ProbeConfig,
    options: &goat2_engine_api::ProbeOptions,
) -> ProviderProbeResult {
    check_provider(factory, config, options, None)
}

fn check_provider(
    factory: &AcpEngineFactory,
    config: &ProbeConfig,
    options: &goat2_engine_api::ProbeOptions,
    startup_failure: Option<String>,
) -> ProviderProbeResult {
    let method = match factory.flavor().auth_policy() {
        AuthPolicy::Eager { method_id } => method_id,
        AuthPolicy::OnRequired { method_id } => {
            method_id.unwrap_or_else(|| "oauth-personal".into())
        }
    };
    let label = antigravity_auth_label(&method);
    let uses_credentials = matches!(method.as_str(), "gemini-api-key" | "agent-platform");
    let auth = ServerProviderAuth {
        auth_type: Some(method.clone()),
        ..auth_status(ServerProviderAuthStatus::Unknown)
    };
    let result = |installed: bool,
                  binary_path: Option<String>,
                  status: ServerProviderState,
                  message: String| ProviderProbeResult {
        slash_commands: None,
        skills: None,
        installed,
        version: None,
        installed_version: None,
        cli: None,
        binary_path,
        status: if config.enabled {
            status
        } else {
            ServerProviderState::Disabled
        },
        auth: auth.clone(),
        provider_sources: None,
        models: Vec::new(),
        catalog_freshness: None,
        catalog_fetched_at: None,
        checked_at: checked_at_now(),
        message: Some(message),
    };
    if !config.enabled {
        return result(
            false,
            None,
            ServerProviderState::Warning,
            "Antigravity is disabled in GOAT settings.".into(),
        );
    }
    let effective_antigravity = if config.antigravity == AntigravityProbeSettings::default()
        && let Some(auth_cfg) = factory.flavor().antigravity_auth_config()
    {
        AntigravityProbeSettings {
            api_key_set: !auth_cfg.api_key.is_empty(),
            gcp_project: auth_cfg.gcp_project,
            gcp_location: auth_cfg.gcp_location,
        }
    } else {
        config.antigravity.clone()
    };
    if let Some(issue) = antigravity_auth_config_issue(&method, &effective_antigravity) {
        // v1: a ProviderSetupError with operation "configure" is not a missing installation.
        return result(true, None, ServerProviderState::Error, issue.into());
    }
    if let Some(message) = startup_failure {
        return result(true, None, ServerProviderState::Error, message);
    }
    let (runtime, _command) = match runtime_and_command(factory, config) {
        Ok(found) => found,
        Err(RuntimeError::Launch(error)) => {
            return result(
                true,
                None,
                ServerProviderState::Error,
                format!("Antigravity could not complete its local health check. {error}"),
            );
        }
        // v1 isMissingInstallation: a resolve detail matching /not installed|missing|incomplete/.
        Err(RuntimeError::Resolve(detail)) => {
            let missing =
                detail == NOT_INSTALLED || detail == CUSTOM_MISSING || detail == MANAGED_INCOMPLETE;
            let message = if detail == NOT_INSTALLED {
                let env = crate::probe::support::instance_environment([]);
                crate::probe::support::with_login_shell_path_note(detail, &env)
            } else {
                detail.into()
            };
            return result(!missing, None, ServerProviderState::Error, message);
        }
    };
    let binary_path = Some(runtime.executable.to_string_lossy().into_owned());
    // v1: a managed release's version is known without starting it.
    let known_version = runtime.version.clone();
    if options.refresh_models {
        start_catalog(factory, config, &runtime.executable, Claim::Refresh);
    } else if !options.skip_heavy_spawn && factory.flavor().observed_account().is_none() {
        start_catalog(factory, config, &runtime.executable, Claim::Due);
    }
    let inventory = factory
        .flavor()
        .antigravity_accounts()
        .and_then(|a| a.observed_catalog(&factory.flavor().account_profile()));
    let (observed, fetched_at, check) = match inventory {
        Some((account, stamp, check)) => (Some(account), stamp, check),
        None => (
            factory.flavor().observed_account(),
            None,
            CatalogCheck::Idle,
        ),
    };
    match observed {
        // v1 onSessionStarted + applyCheck: ready, no message.
        Some(ObservedAccount::SignedIn {
            models,
            version,
            can_logout,
            email,
            plan,
        }) => {
            let effective_label = plan
                .filter(|p| !p.eq_ignore_ascii_case("Google OAuth"))
                .unwrap_or_else(|| label.to_owned());
            let accounts = factory.flavor().antigravity_accounts().unwrap_or_default();
            let profile = factory.flavor().account_profile();
            ProviderProbeResult {
                version: version.or(known_version),
                catalog_freshness: Some(
                    if fetched_at.is_none()
                        || matches!(check, CatalogCheck::Running | CatalogCheck::Failed { .. })
                    {
                        goat2_contracts::CatalogFreshness::Cached
                    } else {
                        goat2_contracts::CatalogFreshness::Live
                    },
                ),
                catalog_fetched_at: fetched_at,
                models,
                slash_commands: Some(accounts.commands(&profile)),
                skills: Some(accounts.skills(&profile)),
                auth: ServerProviderAuth {
                    auth_type: Some(method.clone()),
                    source: Some(if uses_credentials {
                        if method == "agent-platform" {
                            goat2_contracts::ProviderAuthSource::CloudIam
                        } else {
                            goat2_contracts::ProviderAuthSource::ByokApiKey
                        }
                    } else {
                        goat2_contracts::ProviderAuthSource::SubscriptionOauth
                    }),
                    label: Some(effective_label),
                    email,
                    can_logout: Some(can_logout && !uses_credentials),
                    ..auth_status(ServerProviderAuthStatus::Authenticated)
                },
                message: None,
                ..result(true, binary_path, ServerProviderState::Ready, String::new())
            }
        }
        // v1 markSignedOut: the method and label only for a credentials method.
        Some(ObservedAccount::SignedOut) => ProviderProbeResult {
            version: known_version,
            auth: ServerProviderAuth {
                auth_type: uses_credentials.then(|| method.clone()),
                label: uses_credentials.then(|| label.into()),
                can_logout: Some(false),
                ..auth_status(ServerProviderAuthStatus::Unauthenticated)
            },
            ..result(
                true,
                binary_path,
                ServerProviderState::Warning,
                if uses_credentials {
                    format!("Connect with {label} to use Antigravity and load models.")
                } else {
                    SIGN_IN_MESSAGE.into()
                },
            )
        },
        None => {
            let accounts = factory.flavor().antigravity_accounts();
            let check = accounts
                .map(|a| a.catalog(&factory.flavor().account_profile()))
                .unwrap_or_default();
            let message = match check {
                CatalogCheck::Running => CHECKING_MESSAGE.to_owned(),
                CatalogCheck::Failed { message, .. } => message,
                CatalogCheck::Idle | CatalogCheck::Done if uses_credentials => {
                    format!("Antigravity is installed. Connect with {label} to load models.")
                }
                CatalogCheck::Idle | CatalogCheck::Done => AUTH_UNCHECKED_MESSAGE.into(),
            };
            ProviderProbeResult {
                version: known_version,
                ..result(true, binary_path, ServerProviderState::Warning, message)
            }
        }
    }
}

#[cfg(test)]
#[path = "probe_antigravity/tests.rs"]
mod tests;
