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
    match method {
        "oauth-business" => "Gemini Enterprise",
        "gemini-api-key" => "Gemini API key",
        "agent-platform" => "Agent Platform",
        _ => "Google account",
    }
}

/// v1 `antigravityAuthConfigIssue` (antigravityAuthSupport.ts:129-144).
pub fn antigravity_auth_config_issue(
    method: &str,
    settings: &AntigravityProbeSettings,
) -> Option<&'static str> {
    let gcp = !settings.gcp_project.is_empty() && !settings.gcp_location.is_empty();
    match method {
        "oauth-business" if !gcp => Some(
            "Gemini Enterprise needs a GCP project and location in the Antigravity provider settings.",
        ),
        "gemini-api-key" if !settings.api_key_set => {
            Some("Enter a Gemini API key in the Antigravity provider settings.")
        }
        "agent-platform" if !settings.api_key_set && !gcp => Some(
            "Agent Platform needs an API key, or a GCP project and location, in the Antigravity provider settings.",
        ),
        _ => None,
    }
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

/// The runtime a probe or session uses (v1 `AntigravityExecutable` without the harness).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedRuntime {
    pub executable: PathBuf,
    /// Known without starting it only for a managed release (its install record).
    pub version: Option<String>,
    pub managed: bool,
}

/// v1 `managedDirectory` (AntigravityInstallation.ts:154-159): `<baseDir>/tools/antigravity-acp/<platform>-<arch>`,
/// with Node's platform and architecture names.
pub fn managed_directory(base_dir: &Path) -> PathBuf {
    let platform = match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        other => other,
    };
    base_dir
        .join("tools")
        .join("antigravity-acp")
        .join(format!("{platform}-{arch}"))
}

fn executable_with_size(path: &Path, bytes: u64) -> bool {
    std::fs::metadata(path).is_ok_and(|m| {
        #[cfg(unix)]
        let runnable = {
            use std::os::unix::fs::PermissionsExt;
            m.permissions().mode() & 0o111 != 0
        };
        #[cfg(not(unix))]
        let runnable = true;
        m.is_file() && m.len() == bytes && runnable
    })
}

/// v1 `completedRelease` (AntigravityInstallation.ts:189-226) for the active release named in
/// `active.json`. None: no managed release is active. The withdrawn-version check of the model
/// manifest is not carried.
fn managed_release(managed: &Path) -> Option<Result<ResolvedRuntime, &'static str>> {
    let active = managed.join("active.json");
    if !active.exists() {
        return None;
    }
    // A UTF-8 BOM (a record saved by a Windows editor) is not JSON; it is dropped
    // (fuck-powershell `windows-utf8-bom-json-parse`).
    let read = |path: &Path| -> Option<serde_json::Value> {
        let text = std::fs::read_to_string(path).ok()?;
        serde_json::from_str(text.strip_prefix('\u{FEFF}').unwrap_or(&text)).ok()
    };
    let Some(release_id) = read(&active)
        .and_then(|v| v.get("releaseId")?.as_str().map(str::to_owned))
        .filter(|id| {
            id.len() == 64
                && id
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
    else {
        return Some(Err(UNREADABLE));
    };
    let directory = managed.join("versions").join(&release_id);
    let Some(record) = read(&directory.join(RELEASE_RECORD)) else {
        return Some(Err(UNREADABLE));
    };
    let windows = cfg!(windows);
    let file = |key: &str| -> Option<(String, u64)> {
        let entry = record.get(key)?;
        Some((
            entry.get("name")?.as_str()?.to_owned(),
            entry.get("bytes")?.as_u64().filter(|b| *b > 0)?,
        ))
    };
    let version = record
        .get("version")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let complete = || -> Option<ResolvedRuntime> {
        if record.get("releaseId")?.as_str()? != release_id {
            return None;
        }
        let (name, bytes) = file("executable")?;
        let harness = record.get("harness").filter(|h| !h.is_null());
        match harness {
            None if name != if windows { "agy.exe" } else { "antigravity" } => return None,
            None => {}
            Some(_) => {
                let (harness, harness_bytes) = file("harness")?;
                if name != crate::agents::antigravity::RUNTIME_PROGRAM
                    || harness != crate::agents::antigravity::HARNESS_FILE
                    || !executable_with_size(&directory.join(&harness), harness_bytes)
                {
                    return None;
                }
            }
        }
        let executable = directory.join(&name);
        executable_with_size(&executable, bytes).then(|| ResolvedRuntime {
            executable,
            version: version.map(str::to_owned),
            managed: true,
        })
    };
    Some(complete().ok_or(MANAGED_INCOMPLETE))
}

/// v1 `AntigravityInstallation.resolve` (AntigravityInstallation.ts:272-308): the custom
/// executable; else the active managed release under `managed` (GOAT 2's own data dir, never
/// another app's); else the runtime and then `agy` on PATH. Err: v1's resolve detail.
pub fn resolve_antigravity_runtime(
    custom: Option<&Path>,
    default_program: &Path,
    env: &std::collections::BTreeMap<String, String>,
    managed: Option<&Path>,
) -> Result<ResolvedRuntime, &'static str> {
    let external = |executable| ResolvedRuntime {
        executable,
        version: None,
        managed: false,
    };
    if let Some(custom) = custom.filter(|c| !c.as_os_str().is_empty()) {
        return resolve_executable(custom, None, env)
            .map(external)
            .ok_or(CUSTOM_MISSING);
    }
    if let Some(release) = managed.and_then(managed_release) {
        return release;
    }
    if let Some(found) = [default_program, Path::new("agy")]
        .into_iter()
        .find_map(|candidate| resolve_executable(candidate, None, env))
    {
        return Ok(external(found));
    }
    // Installed by hand where the PATH of an app started outside a terminal does not reach:
    // Google's installer (`~/.local/bin`), a Node manager, or Homebrew.
    #[cfg(unix)]
    {
        let home = env.get("HOME").filter(|h| !h.is_empty()).map(PathBuf::from);
        let dirs = home
            .iter()
            .flat_map(|home| super::support::USER_BIN_DIRS.iter().map(|d| home.join(d)))
            .chain(super::support::SYSTEM_BIN_DIRS.iter().map(PathBuf::from));
        for dir in dirs {
            if let Some(found) = resolve_executable(&dir.join("agy"), None, env) {
                return Ok(external(found));
            }
        }
    }
    Err(NOT_INSTALLED)
}

/// [resolve_antigravity_runtime] without a managed directory.
pub fn resolve_antigravity_executable(
    custom: Option<&Path>,
    default_program: &Path,
    env: &std::collections::BTreeMap<String, String>,
) -> Result<PathBuf, &'static str> {
    resolve_antigravity_runtime(custom, default_program, env, None).map(|r| r.executable)
}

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
                        acp.session.mark_disposable(owner).await;
                        probe_catalog_model_thinking(
                            factory,
                            &acp.session,
                            &wake,
                            total_timeout,
                            check_deadline,
                            per_model_timeout,
                        )
                        .await;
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

/// Preflight only competing agy CLIs. Never start the standalone ACP
/// bundle to ask for a version, or turn a configured path into a PATH search.
pub(crate) async fn select_cli(
    runtime: &mut ResolvedRuntime,
    command: &crate::flavor::LaunchCommand,
    config: &mut ProbeConfig,
    timeout: std::time::Duration,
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
        let selected =
            super::support::select_for_action(program, &env, &config.sensitive_env, timeout)
                .await?;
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
        && let Err(message) = select_cli(&mut runtime, &command, config, LOGIN_STATUS_TIMEOUT).await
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
                slash_commands: Some(
                    factory
                        .flavor()
                        .antigravity_accounts()
                        .map(|accounts| accounts.commands(&factory.flavor().account_profile()))
                        .unwrap_or_default(),
                ),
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
mod tests {
    use super::*;

    #[test]
    fn labels_and_settings_issues_match_v1() {
        assert_eq!(antigravity_auth_label("oauth-personal"), "Google account");
        assert_eq!(antigravity_auth_label("gemini-api-key"), "Gemini API key");
        let none = AntigravityProbeSettings::default();
        assert_eq!(antigravity_auth_config_issue("oauth-personal", &none), None);
        assert_eq!(
            antigravity_auth_config_issue("gemini-api-key", &none),
            Some("Enter a Gemini API key in the Antigravity provider settings.")
        );
        let gcp = AntigravityProbeSettings {
            api_key_set: false,
            gcp_project: "p".into(),
            gcp_location: "l".into(),
        };
        assert_eq!(antigravity_auth_config_issue("agent-platform", &gcp), None);
        assert!(antigravity_auth_config_issue("oauth-business", &none).is_some());
    }

    #[test]
    fn resolution_prefers_custom_then_runtime_then_agy() {
        let dir = tempfile::tempdir().unwrap();
        let env = std::collections::BTreeMap::from([(
            "PATH".to_owned(),
            dir.path().to_string_lossy().into_owned(),
        )]);
        assert_eq!(
            resolve_antigravity_executable(None, Path::new("agy_acp_server"), &env),
            Err(NOT_INSTALLED)
        );
        // Only an executable file counts (v1 AntigravityInstallationLookup.ts:60-70): on Windows
        // one with a PATHEXT extension (an extensionless `agy` is not a program there). The
        // lookup names the file with PATHEXT's spelling (`.CMD`), as v1's `which` does.
        let agy = dir
            .path()
            .join(if cfg!(windows) { "agy.CMD" } else { "agy" });
        std::fs::write(&agy, b"").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&agy, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(
            resolve_antigravity_executable(None, Path::new("agy_acp_server"), &env),
            Ok(agy)
        );
        assert_eq!(
            resolve_antigravity_executable(
                Some(Path::new("/goat2-no/agy")),
                Path::new("agy_acp_server"),
                &env
            ),
            Err(CUSTOM_MISSING)
        );
    }

    #[cfg(unix)]
    fn executable(path: &Path, body: &[u8]) {
        crate::test_script::write_script(path, std::str::from_utf8(body).unwrap());
    }

    /// `agy` installed into a user folder that the PATH of an app started outside a terminal lacks
    /// (Google's installer, npm, Volta, pnpm, Bun) is still found, in that order, and nothing is
    /// found while no folder has it.
    #[cfg(unix)]
    #[test]
    fn agy_outside_the_app_path_is_found_in_the_usual_user_folders() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let env = std::collections::BTreeMap::from([
            ("PATH".to_owned(), elsewhere.to_string_lossy().into_owned()),
            ("HOME".to_owned(), home.to_string_lossy().into_owned()),
        ]);
        let program = Path::new("agy_acp_server");
        assert_eq!(
            resolve_antigravity_runtime(None, program, &env, None),
            Err(NOT_INSTALLED)
        );
        for folder in [
            ".bun/bin",
            ".local/share/pnpm",
            ".volta/bin",
            ".npm-global/bin",
            ".local/bin",
        ] {
            let bin = home.join(folder);
            std::fs::create_dir_all(&bin).unwrap();
            executable(&bin.join("agy"), b"#!/bin/sh\n");
            let found = resolve_antigravity_runtime(None, program, &env, None).unwrap();
            assert_eq!(found.executable, bin.join("agy"), "{folder}");
            assert!(!found.managed);
        }
    }

    /// v1 resolve (AntigravityInstallation.ts:272-308) and completedRelease (:189-226): the
    /// active managed release wins over PATH, with the version from its install record; a record
    /// that does not match its files is "incomplete"; a custom executable wins over both.
    #[cfg(unix)]
    #[test]
    fn an_active_managed_release_wins_over_path() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        executable(&bin.join("agy"), b"#!/bin/sh\n");
        let env = std::collections::BTreeMap::from([(
            "PATH".to_owned(),
            bin.to_string_lossy().into_owned(),
        )]);
        let managed = managed_directory(dir.path());
        let program = Path::new("agy_acp_server");
        let path_only = resolve_antigravity_runtime(None, program, &env, Some(&managed)).unwrap();
        assert_eq!(
            (path_only.executable, path_only.managed),
            (bin.join("agy"), false)
        );

        let id = "d".repeat(64);
        let release = managed.join("versions").join(&id);
        std::fs::create_dir_all(&release).unwrap();
        executable(&release.join("antigravity"), b"runtime");
        std::fs::write(
            managed.join("active.json"),
            // With a UTF-8 BOM, as a Windows editor saves it (windows-utf8-bom-json-parse).
            format!("\u{FEFF}{{\"releaseId\":\"{id}\"}}"),
        )
        .unwrap();
        let record = |bytes: u64| {
            serde_json::json!({"releaseId": id, "version": "1.5.18", "harness": null,
                "executable": {"name": "antigravity", "bytes": bytes}})
            .to_string()
        };
        std::fs::write(release.join(RELEASE_RECORD), record(7)).unwrap();
        let resolved = resolve_antigravity_runtime(None, program, &env, Some(&managed)).unwrap();
        assert_eq!(resolved.executable, release.join("antigravity"));
        assert_eq!(resolved.version.as_deref(), Some("1.5.18"));
        assert!(resolved.managed);

        std::fs::write(release.join(RELEASE_RECORD), record(8)).unwrap();
        assert_eq!(
            resolve_antigravity_runtime(None, program, &env, Some(&managed)),
            Err(MANAGED_INCOMPLETE)
        );
        let custom =
            resolve_antigravity_runtime(Some(&bin.join("agy")), program, &env, Some(&managed));
        assert_eq!(custom.unwrap().executable, bin.join("agy"));
    }

    /// The catalog check is bounded: an agent that never answers ends as v1's timeout message
    /// (on tokio's paused clock; the bound is below the engine's own handshake timeout).
    #[cfg(unix)]
    #[tokio::test(start_paused = true)]
    async fn a_catalog_check_that_hangs_times_out() {
        use crate::agents::antigravity::{Antigravity, AntigravityInstallation, AntigravityLaunch};
        use crate::agents::antigravity_auth::AntigravityProfile;
        let dir = tempfile::tempdir().unwrap();
        let agent = dir.path().join("agy");
        executable(&agent, b"#!/bin/sh\nexec sleep 30\n");
        let flavor = Antigravity {
            launch: Some(AntigravityLaunch {
                installation: AntigravityInstallation::external(agent.clone()),
                profile: AntigravityProfile::new(&dir.path().join("profile"), "true".into()),
                runtime_temp_directory: None,
                base_env: Some(Default::default()),
            }),
            ..Default::default()
        };
        let factory = AcpEngineFactory::new(std::sync::Arc::new(flavor));
        let spec = super::super::probe_spec(dir.path(), None);
        let started = tokio::time::Instant::now();
        let timeout = std::time::Duration::from_millis(300);
        let outcome = check_catalog(
            factory,
            spec,
            timeout,
            CATALOG_MODEL_PROBE_STEP_TIMEOUT,
            &mut None,
        )
        .await;
        assert_eq!(outcome, Err(REFRESH_TIMED_OUT.to_owned()));
        assert_eq!(started.elapsed(), timeout);
    }

    /// Pool review of 58fbfdc75a (P1): a refresh queued behind a check is handed to a new task
    /// when the check ends or its holder is aborted; a sign-in's recheck between that handoff and
    /// the task's first step takes the check over, so the task starts no session and the sign-in
    /// keeps the check, with the refresh still queued: the sign-in's end runs it once (pool
    /// review of 5bb8359c74, P2). The current-thread runtime runs the spawned task only once the
    /// test awaits, which places the recheck in that gap without a sleep. The runtime records
    /// each process start, so the test counts the agy processes that ran; every wait is bounded
    /// only as a hang guard.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_rerun_a_sign_in_took_over_before_it_ran_starts_no_session() {
        use crate::agents::antigravity::{Antigravity, AntigravityInstallation, AntigravityLaunch};
        use crate::agents::antigravity_account::CatalogCheck;
        use crate::agents::antigravity_auth::AntigravityProfile;
        const GUARD: std::time::Duration = std::time::Duration::from_secs(20);
        let dir = tempfile::tempdir().unwrap();
        let agent = dir.path().join("agy");
        let marker = dir.path().join("starts");
        let script = format!("#!/bin/sh\necho start >> '{}'\nexit 1\n", marker.display());
        executable(&agent, script.as_bytes());
        let started = || {
            std::fs::read_to_string(&marker)
                .unwrap_or_default()
                .lines()
                .count()
        };
        let flavor = Antigravity {
            launch: Some(AntigravityLaunch {
                installation: AntigravityInstallation::external(agent.clone()),
                profile: AntigravityProfile::new(&dir.path().join("profile"), "true".into()),
                runtime_temp_directory: None,
                base_env: Some(Default::default()),
            }),
            ..Default::default()
        };
        let factory = AcpEngineFactory::new(std::sync::Arc::new(flavor));
        let accounts = factory.flavor().antigravity_accounts().unwrap();
        let profile = factory.flavor().account_profile();
        let (seen, mut starts) = tokio::sync::mpsc::unbounded_channel();
        accounts.watch_check_starts(seen, None);
        let (changed, mut ended) = tokio::sync::mpsc::unbounded_channel();
        accounts.on_change(std::sync::Arc::new(move |id: &str| {
            let _ = changed.send(id.to_owned());
        }));
        let config = ProbeConfig::default();
        for (round, aborted) in [false, true].into_iter().enumerate() {
            let claim = accounts.request_catalog(&profile).expect("starts");
            assert_eq!(accounts.request_catalog(&profile), None); // a refresh queued behind it
            let hold = hold_catalog(&factory, &config, &agent, claim).unwrap();
            if aborted {
                drop(hold);
            } else {
                hold.end(Ok(()));
            }
            let sign_in = accounts.recheck(&profile).expect("kept");
            let step = tokio::time::timeout(GUARD, starts.recv());
            let (rerun, current) = step
                .await
                .expect("hang guard")
                .expect("the rerun task runs");
            assert_ne!(rerun, claim, "aborted: {aborted}");
            assert!(
                !current,
                "aborted: {aborted}: the superseded rerun started a session"
            );
            assert_eq!(accounts.catalog(&profile), CatalogCheck::Running);
            assert_eq!(
                started(),
                round,
                "aborted: {aborted}: no agy process started"
            );
            // The sign-in still holds the check, the refresh still queued: the sign-in's end runs
            // it once, as a fresh claim that starts agy.
            hold_catalog(&factory, &config, &agent, sign_in)
                .unwrap()
                .end(Ok(()));
            let step = tokio::time::timeout(GUARD, starts.recv());
            let (next, current) = step.await.expect("hang guard").expect("the refresh runs");
            assert!(
                current && next != rerun && next != sign_in,
                "aborted: {aborted}"
            );
            let end = tokio::time::timeout(GUARD, ended.recv());
            assert_eq!(
                end.await.expect("hang guard").as_deref(),
                Some("antigravity")
            );
            assert_eq!(
                started(),
                round + 1,
                "aborted: {aborted}: one agy process per refresh"
            );
            assert!(matches!(
                accounts.catalog(&profile),
                CatalogCheck::Failed { .. }
            ));
            assert!(starts.try_recv().is_err() && ended.try_recv().is_err());
        }
    }

    /// Pool review of c1867db9a1 (P2): a queued refresh's run passed its start check, and a
    /// sign-in takes the check over before that run starts agy (the test seam holds the run right
    /// after `start_run`). The sign-in's run starts only once the superseded run has stopped,
    /// which starts no agy, and the refresh is still owed: it runs once after the sign-in's check.
    /// The agent records each process start; every wait is bounded only as a hang guard.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_sign_in_taking_over_a_started_rerun_waits_for_it_and_keeps_the_refresh() {
        use crate::agents::antigravity::{Antigravity, AntigravityInstallation, AntigravityLaunch};
        use crate::agents::antigravity_auth::AntigravityProfile;
        const GUARD: std::time::Duration = std::time::Duration::from_secs(20);
        let dir = tempfile::tempdir().unwrap();
        let agent = dir.path().join("agy");
        let marker = dir.path().join("starts");
        let script = format!("#!/bin/sh\necho start >> '{}'\nexit 1\n", marker.display());
        executable(&agent, script.as_bytes());
        let started = || {
            std::fs::read_to_string(&marker)
                .unwrap_or_default()
                .lines()
                .count()
        };
        let flavor = Antigravity {
            launch: Some(AntigravityLaunch {
                installation: AntigravityInstallation::external(agent.clone()),
                profile: AntigravityProfile::new(&dir.path().join("profile"), "true".into()),
                runtime_temp_directory: None,
                base_env: Some(Default::default()),
            }),
            ..Default::default()
        };
        let factory = AcpEngineFactory::new(std::sync::Arc::new(flavor));
        let accounts = factory.flavor().antigravity_accounts().unwrap();
        let profile = factory.flavor().account_profile();
        let gate = std::sync::Arc::new(tokio::sync::Semaphore::new(0));
        let (seen, mut starts) = tokio::sync::mpsc::unbounded_channel();
        accounts.watch_check_starts(seen, Some(gate.clone()));
        let (changed, mut ended) = tokio::sync::mpsc::unbounded_channel();
        accounts.on_change(std::sync::Arc::new(move |id: &str| {
            let _ = changed.send(id.to_owned());
        }));
        let config = ProbeConfig::default();
        type Starts = tokio::sync::mpsc::UnboundedReceiver<(
            crate::agents::antigravity_account::CatalogClaim,
            bool,
        )>;
        async fn next_start(
            starts: &mut Starts,
        ) -> (crate::agents::antigravity_account::CatalogClaim, bool) {
            let step = tokio::time::timeout(GUARD, starts.recv());
            step.await.expect("hang guard").expect("a run reports")
        }

        let claim = accounts.request_catalog(&profile).expect("starts");
        assert_eq!(accounts.request_catalog(&profile), None); // a refresh queued behind it
        hold_catalog(&factory, &config, &agent, claim)
            .unwrap()
            .end(Ok(()));
        let (rerun, current) = next_start(&mut starts).await;
        assert!(
            current,
            "the refresh's run passed start_run and is held there"
        );
        let sign_in = accounts.recheck(&profile).expect("kept");
        gate.close(); // every run goes on from here
        let mut hold = hold_catalog(&factory, &config, &agent, sign_in).unwrap();
        let start = tokio::time::timeout(GUARD, hold.start_run());
        assert!(start.await.expect("hang guard"), "the sign-in's run starts");
        assert_eq!(next_start(&mut starts).await, (sign_in, true));
        assert_eq!(started(), 0, "the superseded run started agy");
        let outcome = catalog_check_within(&factory, &config, &agent, GUARD).await;
        assert_eq!(started(), 1, "only the sign-in's agy ran");
        hold.end(outcome);
        let (next, current) = next_start(&mut starts).await;
        assert!(
            current && next != rerun && next != sign_in,
            "the refresh still runs"
        );
        let end = tokio::time::timeout(GUARD, ended.recv());
        assert_eq!(
            end.await.expect("hang guard").as_deref(),
            Some("antigravity")
        );
        assert_eq!(started(), 2, "one agy for the sign-in, one for the refresh");
        assert!(starts.try_recv().is_err() && ended.try_recv().is_err());
    }

    #[test]
    fn antigravity_probe_sets_can_logout_from_agent_capability_and_auth_mode() {
        let dir = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        let agy = dir.path().join("agy");
        #[cfg(unix)]
        crate::test_script::write_script(&agy, "#!/bin/sh\nexit 0\n");
        // Windows runs only a file with a PATHEXT extension.
        #[cfg(not(unix))]
        let agy = dir.path().join("agy.cmd");
        #[cfg(not(unix))]
        std::fs::write(&agy, "@exit /b 0\r\n").unwrap();
        let profile_dir = dir.path().join("profile");
        let build = |auth: crate::agents::antigravity_auth::AntigravityAuthConfig,
                     can_logout: bool| {
            let flavor = crate::agents::antigravity::Antigravity {
                auth,
                launch: Some(crate::agents::antigravity::AntigravityLaunch {
                    installation: crate::agents::antigravity::AntigravityInstallation::external(
                        agy.clone(),
                    ),
                    profile: crate::agents::antigravity_auth::AntigravityProfile::new(
                        &profile_dir,
                        String::new(),
                    ),
                    runtime_temp_directory: None,
                    base_env: None,
                }),
                ..crate::agents::antigravity::Antigravity::default()
            };
            flavor.accounts.session_started_with_logout(
                &profile_dir,
                &crate::wire::SessionSetup::default(),
                false,
                Some("1.6.0"),
                can_logout,
            );
            let accounts = flavor.accounts.clone();
            let factory = AcpEngineFactory::new(std::sync::Arc::new(flavor));
            let config = ProbeConfig {
                launch: Some(goat2_engine_api::LaunchSpec {
                    binary: Some(agy.clone()),
                    args: Vec::new(),
                    env: std::collections::BTreeMap::new(),
                }),
                ..ProbeConfig::default()
            };
            let result = check_antigravity_provider(&factory, &config);
            let claim = accounts.request_catalog(&profile_dir).unwrap();
            let checking = check_antigravity_provider(&factory, &config);
            assert_eq!(
                checking.catalog_freshness,
                Some(goat2_contracts::CatalogFreshness::Cached)
            );
            assert!(
                accounts
                    .end_catalog(&profile_dir, claim, Err("offline".into()))
                    .is_none()
            );
            let failed = check_antigravity_provider(&factory, &config);
            assert_eq!(
                failed.catalog_freshness,
                Some(goat2_contracts::CatalogFreshness::Cached)
            );
            assert!(result.catalog_fetched_at.is_some());
            assert_eq!(result.catalog_fetched_at, failed.catalog_fetched_at);
            result
        };

        let oauth_logout = build(
            crate::agents::antigravity_auth::AntigravityAuthConfig::default(),
            true,
        );
        assert_eq!(
            oauth_logout.auth.status,
            ServerProviderAuthStatus::Authenticated
        );
        assert_eq!(oauth_logout.auth.can_logout, Some(true));

        let oauth_no_logout = build(
            crate::agents::antigravity_auth::AntigravityAuthConfig::default(),
            false,
        );
        assert_eq!(oauth_no_logout.auth.can_logout, Some(false));

        let api_key_mode = build(
            crate::agents::antigravity_auth::AntigravityAuthConfig {
                auth_method: crate::agents::antigravity_auth::AntigravityAuthMethod::GeminiApiKey,
                api_key: "test-key".into(),
                ..Default::default()
            },
            true,
        );
        assert_eq!(api_key_mode.auth.can_logout, Some(false));
    }

    #[cfg(unix)]
    #[test]
    fn resolve_antigravity_runtime_falls_back_to_home_local_bin_agy() {
        let dir = tempfile::tempdir().unwrap();
        let local_bin = dir.path().join(".local").join("bin");
        std::fs::create_dir_all(&local_bin).unwrap();
        let agy = local_bin.join("agy");
        crate::test_script::write_script(&agy, "#!/bin/sh\necho 1.5.25\n");

        let mut env = std::collections::BTreeMap::new();
        env.insert("PATH".into(), "/nonexistent-path-only".into());
        env.insert("HOME".into(), dir.path().display().to_string());

        let found = resolve_antigravity_runtime(None, Path::new("agy_acp_server"), &env, None)
            .expect("should find ~/.local/bin/agy fallback");
        assert_eq!(found.executable, agy);
        assert!(!found.managed);
    }
}
