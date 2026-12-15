//! What Antigravity sessions showed about the Google account and its models, for the status
//! probe. The probe never starts the runtime (one launch unpacks about 1 GB), so in v1 the row's
//! sign-in state and model list come from the sessions the driver ran: a session that opened means
//! the account is signed in and lists its models; a session that asked for sign-in means it is not.
//!
//! v1 `apps/server/src/provider/AntigravityProvider.ts` at 916b5ccc1b2:
//! - `buildAntigravityModelsFromSession` (:103-162), `sessionModelSlug` (:97-101),
//!   `thinkingCapabilities` / `selectOptionValues` / `mergeLiveThinkingConfig` (:73-95)
//! - `observeThinkingLevels` (:288-307)
//! - `onSessionStarted` (:499-560: signed in, the session's models, the agent's version)
//! - `onConfigOptionsUpdated` (:574-597: a live session's model list, kept only while signed in)
//! - `markSignedOut` / `clearAccountMetadata` (:651-698), wired as `onAuthRequired` (:760)
//! - `antigravityThinkingConfig` (`acp/AntigravityAcpSupport.ts:274-279`)
//!
//! v1 keeps this in the provider's in-memory draft for the server's life; here it lives as long as
//! the factory (the host process), one entry per Antigravity profile, so a second instance's
//! account never shows on the first. Usage limits, slash commands, skills and runtime modes of the
//! v1 draft are not carried (GOAT 2's probe row has no field for them yet).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use goat2_contracts::{ModelCapabilities, ProviderOptionDescriptor, ServerProviderModel};
use serde_json::Value;

use super::antigravity::ANTIGRAVITY_DEFAULT_MODEL;
use crate::flavor::ObservedAccount;
use crate::probe::models::{acp_provider_option_descriptors, flatten_select_choices};
use crate::probe::support::{create_model_capabilities, empty_capabilities};
use crate::wire::{ModelState, SessionSetup};

/// Profiles kept at most (one per Antigravity instance; the bound only guards memory). A new
/// profile past it evicts one whose check is not running; with every check running it is not
/// kept (its claims refuse, its observations are dropped).
const MAX_PROFILES: usize = 64;
/// [Profile::owner] of a running check no claim holds: a cancelled sign-in left a refresh owed
/// by a superseded run that may still end it; the replacement waits for that run's hold.
const NO_HOLDER: u64 = 0;
/// A failed model catalog check is tried again on a probe this long after it ended (v1 retries
/// on the next provider refresh; GOAT 2's first probe runs it unasked, so it is spaced out).
pub const CATALOG_RETRY: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// The thinking option each model reported when it was selected; `None` means it has none
/// (v1 `AntigravityThinkingLevels`).
type ThinkingLevels = HashMap<String, Option<Value>>;

/// The model catalog check of one profile (v1 `refreshModels`, AntigravityDriver.ts:827-875).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum CatalogCheck {
    /// Never run.
    #[default]
    Idle,
    Running,
    /// Ended without a session; `message` says why (shown on the row).
    Failed {
        message: String,
        at: std::time::Instant,
    },
    /// Ended (a session opened, or the agent asked for sign-in).
    Done,
}

/// Who holds a profile's running catalog check: [AntigravityAccounts::end_catalog] acts only for
/// the current holder, so a check whose claim was taken over (by a sign-in) ends without effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use = "only the claim's holder can end the check"]
pub struct CatalogClaim(u64);

/// Starts the run a refresh queued behind a check, held by the fresh claim it is given.
pub type CatalogRerun = Box<dyn Fn(CatalogClaim) + Send + Sync>;

/// The task running a claimed catalog check holds it here. [Self::end] records how it ended;
/// dropped first (the task was aborted: a sign-in cancelled, logged out or timed out, or the
/// runtime shutting down), the check is given up for this claim only, so it is not left running
/// under a holder that is gone: a refresh queued behind it starts, else the check is idle again
/// and the next probe or refresh starts one. A claim a newer holder took over changes nothing.
#[must_use = "dropping the hold gives the check up"]
pub struct CatalogHold {
    accounts: AntigravityAccounts,
    profile: PathBuf,
    instance: String,
    claim: Option<CatalogClaim>,
    rerun: CatalogRerun,
    /// The profile's run, held from [Self::start_run] until the hold ends or is dropped.
    run: Option<tokio::sync::OwnedMutexGuard<()>>,
}

impl CatalogHold {
    /// [AntigravityAccounts::end_catalog] for the held claim; a refresh queued meanwhile starts
    /// through the hold's rerun. The caller tells the host the row changed.
    pub fn end(mut self, outcome: Result<(), String>) {
        if let Some(claim) = self.claim.take()
            && let Some(next) = self.accounts.end_catalog(&self.profile, claim, outcome)
        {
            (self.rerun)(next);
        }
    }

    /// Wait until no other run of the profile is live, then whether the held claim still holds
    /// the running check; if so its run starts and holds the profile until this hold ends, so no
    /// two runs (and agy sessions) of a profile overlap. Every run calls this before it starts a
    /// session: a sign-in may have taken the check over meanwhile, and the sign-in's check then
    /// runs instead, with the refresh still queued behind it. A sign-in's run waits here until a
    /// run it took over has stopped ([Self::superseded]).
    pub async fn start_run(&mut self) -> bool {
        let Some(claim) = self.claim else {
            return false;
        };
        let run = self.accounts.run_lock(&self.profile).lock_owned().await;
        let current = self.accounts.start_run(&self.profile, claim);
        if current {
            self.run = Some(run);
        }
        #[cfg(test)]
        {
            let seams = self.accounts.check_starts.lock().expect("accounts").clone();
            if let Some((seen, gate)) = seams {
                let _ = seen.send((claim, current));
                if current && let Some(gate) = gate {
                    let _ = gate.acquire().await;
                }
            }
        }
        current
    }

    /// Returns once a sign-in has taken the held check over (at once if it already has); the run
    /// then stops, and dropping it stops its agent.
    pub async fn superseded(&self) {
        let Some(claim) = self.claim else {
            return;
        };
        loop {
            let taken = self.accounts.takeovers.notified();
            tokio::pin!(taken);
            taken.as_mut().enable();
            if !self.accounts.holds(&self.profile, claim) {
                return;
            }
            taken.await;
        }
    }
}

impl Drop for CatalogHold {
    fn drop(&mut self) {
        let Some(claim) = self.claim.take() else {
            return;
        };
        // No runtime (it is shutting down): nothing could run a queued refresh.
        let can_rerun = tokio::runtime::Handle::try_current().is_ok();
        match self
            .accounts
            .abandon_catalog(&self.profile, claim, can_rerun)
        {
            Some(Some(next)) => (self.rerun)(next),
            Some(None) => self.accounts.notify(&self.instance),
            None => {}
        }
    }
}

#[derive(Debug, Default)]
struct Profile {
    account: Option<ObservedAccount>,
    models_observed_at: Option<String>,
    slash_commands: Vec<goat2_contracts::ServerProviderSlashCommand>,
    /// v1 `defaultModelSlug`: the model a fresh session opened with.
    default_model: Option<String>,
    thinking: ThinkingLevels,
    catalog: CatalogCheck,
    /// The holder of a running check (meaningless otherwise); [NO_HOLDER] while the replacement
    /// for a cancelled sign-in waits for the superseded run of `requeued_by`.
    owner: u64,
    /// A refresh asked for a new catalog check while one ran: one more runs when it ends.
    rerun: bool,
    /// The running check is the run of a queued refresh that has not ended: a sign-in taking it
    /// over queues that refresh again (the superseded run stops before it records anything).
    rerun_live: bool,
    /// The claim whose live refresh run a sign-in queued again (0: none), owed apart from
    /// `rerun`: if that run still ends (it finished before it saw the takeover), its refresh ran
    /// and only this copy is dropped; a refresh asked for since stays in `rerun`.
    requeued_by: u64,
    /// The hold of `requeued_by` was dropped without ending: that refresh is owed for sure.
    requeued_gone: bool,
    /// Last Antigravity auth config applied to this profile; a change clears cached account state.
    auth_config: Option<super::antigravity_auth::AntigravityAuthConfig>,
    /// Whether the most recent handshake advertised `promptCapabilities.embeddedContext`.
    prompt_embedded_context: bool,
    /// Account identity observed via `agy login --status`.
    email: Option<String>,
    plan: Option<String>,
    /// Monotonic generation bumped on every account switch, logout, or auth config change so
    /// existing idle ACP sessions report `ProgramStatus::Stale` and recycle cleanly.
    account_generation: u64,
}

impl Profile {
    /// Take the queued run: a refresh asked for meanwhile or one a takeover queued again.
    fn take_queued(&mut self) -> bool {
        let queued = self.rerun || self.requeued_by != 0;
        self.rerun = false;
        self.requeued_by = 0;
        self.requeued_gone = false;
        queued
    }

    /// Whether the check waits, with no holder, for the superseded run of `requeued_by`.
    fn awaits_superseded(&self) -> bool {
        self.catalog == CatalogCheck::Running && self.owner == NO_HOLDER
    }
}

/// Called with the instance id whose row changed outside a probe (a catalog check ended).
pub type AccountChanged = Arc<dyn Fn(&str) + Send + Sync>;

/// Shared by every flavor built from one host factory (`with_home` clones it), keyed by profile.
#[derive(Clone, Default)]
pub struct AntigravityAccounts {
    profiles: Arc<Mutex<HashMap<PathBuf, Profile>>>,
    changed: Arc<Mutex<Option<AccountChanged>>>,
    /// The settings sign-in flows of this driver's instances (see [super::antigravity_sign_in]).
    sign_ins: Arc<crate::sign_in::SignInFlows>,
    /// Woken whenever a session of any profile asks for sign-in (a catalog check ends then).
    signed_out: Arc<tokio::sync::Notify>,
    /// Hands out [CatalogClaim]s, unique across profiles for the factory's life (an evicted and
    /// recreated profile never reissues an old claim).
    claims: Arc<std::sync::atomic::AtomicU64>,
    /// One async lock per profile, held by the run that may start a session on it.
    runs: Arc<Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>>,
    /// Woken whenever a sign-in takes a profile's check over ([Self::recheck]).
    takeovers: Arc<tokio::sync::Notify>,
    /// Test seam: each [CatalogHold::start_run] answer, with the claim asked about; a run that
    /// starts then waits for the gate (a closed gate lets every run through).
    #[cfg(test)]
    check_starts: Arc<Mutex<Option<CheckStarts>>>,
}

/// Test seam: where [CatalogHold::start_run] reports its claim and answer.
#[cfg(test)]
type CheckStarts = (
    tokio::sync::mpsc::UnboundedSender<(CatalogClaim, bool)>,
    Option<Arc<tokio::sync::Semaphore>>,
);

impl std::fmt::Debug for AntigravityAccounts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AntigravityAccounts")
            .finish_non_exhaustive()
    }
}

impl AntigravityAccounts {
    pub fn sign_ins(&self) -> Arc<crate::sign_in::SignInFlows> {
        Arc::clone(&self.sign_ins)
    }

    /// Notified (all waiters) each time [Self::sign_in_required] marks a profile signed out.
    pub fn signed_out_wake(&self) -> Arc<tokio::sync::Notify> {
        Arc::clone(&self.signed_out)
    }

    /// Hold `claim` for the task that runs the check of `profile` (the row of `instance`);
    /// `rerun` starts a refresh queued behind it (see [CatalogHold]).
    pub fn hold(
        &self,
        profile: PathBuf,
        instance: String,
        claim: CatalogClaim,
        rerun: CatalogRerun,
    ) -> CatalogHold {
        CatalogHold {
            accounts: self.clone(),
            profile,
            instance,
            claim: Some(claim),
            rerun,
            run: None,
        }
    }

    /// The profile's run lock; locks nobody holds are dropped on the way.
    fn run_lock(&self, profile: &Path) -> Arc<tokio::sync::Mutex<()>> {
        let mut runs = self.runs.lock().expect("antigravity accounts");
        runs.retain(|path, lock| path == profile || Arc::strong_count(lock) > 1);
        Arc::clone(runs.entry(profile.to_path_buf()).or_default())
    }

    /// Whether `claim` holds the profile's running check.
    fn holds(&self, profile: &Path, claim: CatalogClaim) -> bool {
        let profiles = self.profiles.lock().expect("antigravity accounts");
        profiles
            .get(profile)
            .is_some_and(|p| p.catalog == CatalogCheck::Running && p.owner == claim.0)
    }

    /// `f` on the profile, or None when it is new and every kept profile runs a check.
    fn with<T>(&self, profile: &Path, f: impl FnOnce(&mut Profile) -> T) -> Option<T> {
        let mut profiles = self.profiles.lock().expect("antigravity accounts");
        if !profiles.contains_key(profile) && profiles.len() >= MAX_PROFILES {
            let idle = profiles
                .iter()
                .find(|(_, p)| p.catalog != CatalogCheck::Running)
                .map(|(path, _)| path.clone())?;
            profiles.remove(&idle);
        }
        Some(f(profiles.entry(profile.to_path_buf()).or_default()))
    }

    /// Mark the profile's check running, held by a new claim that starts its run at once.
    fn claim(&self, p: &mut Profile) -> CatalogClaim {
        let claim = self
            .claims
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            + 1;
        p.catalog = CatalogCheck::Running;
        p.owner = claim;
        p.rerun_live = false;
        CatalogClaim(claim)
    }

    /// A queued refresh's run, held by a new claim that starts when [Self::start_run] says so;
    /// the refresh stays owed until that run ends.
    fn claim_rerun(&self, p: &mut Profile) -> CatalogClaim {
        forget_signed_out(p);
        let claim = self.claim(p);
        p.rerun_live = true;
        p.requeued_by = 0;
        p.requeued_gone = false;
        claim
    }

    /// Whether `claim` holds the profile's running check (its run then starts).
    fn start_run(&self, profile: &Path, claim: CatalogClaim) -> bool {
        self.holds(profile, claim)
    }

    /// Who hears that a row changed outside a probe (the host refreshes that instance).
    pub fn on_change(&self, changed: AccountChanged) {
        *self.changed.lock().expect("antigravity accounts") = Some(changed);
    }

    pub fn notify(&self, instance_id: &str) {
        let changed = self.changed.lock().expect("antigravity accounts").clone();
        if let Some(changed) = changed {
            changed(instance_id);
        }
    }

    pub fn set_commands(&self, profile: &Path, instance: &str, commands: &[serde_json::Value]) {
        let commands = crate::probe::registry::normalize_registry_commands(commands)
            .slash_commands
            .into_iter()
            .map(|command| goat2_contracts::ServerProviderSlashCommand {
                name: command.name,
                description: command.description,
                input: command
                    .input_hint
                    .map(|hint| goat2_contracts::ServerProviderSlashCommandInput { hint }),
            })
            .collect();
        self.with(profile, |p| p.slash_commands = commands);
        self.notify(instance);
    }

    pub fn commands(&self, profile: &Path) -> Vec<goat2_contracts::ServerProviderSlashCommand> {
        self.profiles
            .lock()
            .expect("antigravity accounts")
            .get(profile)
            .map(|p| p.slash_commands.clone())
            .unwrap_or_default()
    }

    /// Claim the profile's catalog check: Some when it never ran, or failed at least
    /// [CATALOG_RETRY] ago and nothing is known about the account; it is then running.
    pub fn begin_catalog(&self, profile: &Path) -> Option<CatalogClaim> {
        self.with(profile, |p| {
            let due = match &p.catalog {
                CatalogCheck::Idle => true,
                CatalogCheck::Failed { at, .. } => {
                    p.account.is_none() && at.elapsed() >= CATALOG_RETRY
                }
                CatalogCheck::Running | CatalogCheck::Done => false,
            };
            due.then(|| self.claim(p))
        })
        .flatten()
    }

    /// A refresh's claim (v1 `refreshModels` on each `refresh_providers {refreshModels: true}`,
    /// ws.ts:2191-2216): Some when the check starts now, whatever an earlier one found and
    /// without the [CATALOG_RETRY] wait; a "Sign in" an earlier session showed is forgotten so
    /// the new check asks the runtime again. None when a check is running: exactly one more is
    /// queued to start when it ends ([Self::end_catalog]), and further refreshes add nothing.
    pub fn request_catalog(&self, profile: &Path) -> Option<CatalogClaim> {
        self.with(profile, |p| {
            if p.catalog == CatalogCheck::Running {
                p.rerun = true;
                return None;
            }
            forget_signed_out(p);
            Some(self.claim(p))
        })
        .flatten()
    }

    /// Record how the check `claim` holds ended. Some: a refresh queued another run while it
    /// ran; the check stays running, handed in the same lock to the returned fresh claim, and the
    /// caller starts that run (a sign-in's recheck before it starts takes it over like any
    /// claim). A claim no longer held (a sign-in took the check over) changes nothing: None.
    #[must_use = "a queued refresh runs only if the caller starts it"]
    pub fn end_catalog(
        &self,
        profile: &Path,
        claim: CatalogClaim,
        outcome: Result<(), String>,
    ) -> Option<CatalogClaim> {
        self.with(profile, |p| {
            if p.catalog != CatalogCheck::Running || p.owner != claim.0 {
                // A superseded refresh run that still ended: its refresh ran, so the copy the
                // takeover queued is dropped (exactly one run per refresh); newer ones stay.
                if p.requeued_by == claim.0 {
                    p.requeued_by = 0;
                    p.requeued_gone = false;
                    // A cancelled sign-in's replacement waited for this run: only a refresh
                    // asked for since is left to run.
                    if p.awaits_superseded() {
                        if p.take_queued() {
                            return Some(self.claim_rerun(p));
                        }
                        p.catalog = CatalogCheck::Idle;
                    }
                }
                return None;
            }
            if p.take_queued() {
                return Some(self.claim_rerun(p));
            }
            p.catalog = match outcome {
                Ok(()) => CatalogCheck::Done,
                Err(message) => CatalogCheck::Failed {
                    message,
                    at: std::time::Instant::now(),
                },
            };
            None
        })
        .flatten()
    }

    /// The holder of `claim` is gone before it ended the check ([CatalogHold]'s drop).
    /// Some(Some): a refresh queued meanwhile and `can_rerun`; the check stays running, handed to
    /// the returned fresh claim as in [Self::end_catalog], and the caller starts that run.
    /// Some(None): the check is idle again (never ran to an end). None: the claim was no longer
    /// held, nothing changed; or a superseded run that may still end its refresh holds the
    /// profile, and the replacement waits for that run's hold to end or drop (lane-cc-01 review
    /// of 002fa79609, P2: handing it off at once ran the refresh twice).
    fn abandon_catalog(
        &self,
        profile: &Path,
        claim: CatalogClaim,
        can_rerun: bool,
    ) -> Option<Option<CatalogClaim>> {
        self.with(profile, |p| {
            if p.catalog != CatalogCheck::Running || p.owner != claim.0 {
                if p.requeued_by == claim.0 {
                    // The superseded run is gone without ending: its refresh is still owed.
                    if p.awaits_superseded() {
                        return Some(self.hand_off(p, can_rerun));
                    }
                    p.requeued_gone = true;
                }
                return None;
            }
            if p.requeued_by != 0 && !p.requeued_gone && can_rerun {
                p.owner = NO_HOLDER;
                return None;
            }
            Some(self.hand_off(p, can_rerun))
        })
        .flatten()
    }

    /// A queued refresh's run (when `can_rerun`), else the check is idle again.
    fn hand_off(&self, p: &mut Profile, can_rerun: bool) -> Option<CatalogClaim> {
        if p.take_queued() && can_rerun {
            return Some(self.claim_rerun(p));
        }
        p.catalog = CatalogCheck::Idle;
        None
    }

    /// Test seam: hear each [CatalogHold::start_run] answer.
    #[cfg(all(test, unix))]
    pub(crate) fn watch_check_starts(
        &self,
        seen: tokio::sync::mpsc::UnboundedSender<(CatalogClaim, bool)>,
        gate: Option<Arc<tokio::sync::Semaphore>>,
    ) {
        *self.check_starts.lock().expect("antigravity accounts") = Some((seen, gate));
    }

    /// Forget the profile's account (a sign-in changed it) and claim its catalog check for the
    /// caller, who runs it and ends it with [Self::end_catalog]: a probe in between shows
    /// "Checking" and starts no second session on the profile. A check already running loses
    /// its claim (its end changes nothing) and its run is told to stop ([CatalogHold::superseded]);
    /// the caller's run waits for it ([CatalogHold::start_run]). A refresh queued behind it, or
    /// whose run it was, stays queued and runs when the caller's check ends or is given up.
    /// None: the profile could not be kept ([MAX_PROFILES]).
    pub fn recheck(&self, profile: &Path) -> Option<CatalogClaim> {
        let claim = self.with(profile, |p| {
            let live = p.catalog == CatalogCheck::Running && p.rerun_live;
            let next_generation = p.account_generation.wrapping_add(1);
            *p = Profile {
                rerun: p.rerun,
                requeued_by: if live { p.owner } else { p.requeued_by },
                requeued_gone: !live && p.requeued_gone,
                auth_config: std::mem::take(&mut p.auth_config),
                account_generation: next_generation,
                ..Profile::default()
            };
            self.claim(p)
        });
        self.takeovers.notify_waiters();
        claim
    }

    pub fn catalog(&self, profile: &Path) -> CatalogCheck {
        self.profiles
            .lock()
            .expect("antigravity accounts")
            .get(profile)
            .map(|p| p.catalog.clone())
            .unwrap_or_default()
    }

    /// v1 `onSessionStarted`: the account is signed in, with the session's models. A resumed
    /// session is not authoritative for the default model or thinking levels (v1 `resumed`).
    pub fn session_started(
        &self,
        profile: &Path,
        setup: &SessionSetup,
        resumed: bool,
        agent_version: Option<&str>,
    ) {
        self.session_started_with_logout(profile, setup, resumed, agent_version, false);
    }

    /// [Self::session_started] recording whether `initialize` advertised `agentCapabilities.auth.logout`.
    pub fn session_started_with_logout(
        &self,
        profile: &Path,
        setup: &SessionSetup,
        resumed: bool,
        agent_version: Option<&str>,
        can_logout: bool,
    ) {
        self.session_started_with_capabilities(
            profile,
            setup,
            resumed,
            agent_version,
            can_logout,
            false,
        );
    }

    /// [Self::session_started_with_logout] also recording `promptCapabilities.embeddedContext`.
    pub fn session_started_with_capabilities(
        &self,
        profile: &Path,
        setup: &SessionSetup,
        resumed: bool,
        agent_version: Option<&str>,
        can_logout: bool,
        prompt_embedded_context: bool,
    ) {
        let authoritative = !resumed;
        self.with(profile, |p| {
            if authoritative && let Some(slug) = session_model_slug(setup) {
                p.default_model = Some(slug);
            }
            let meta_covered = observe_meta_thinking_levels(
                &mut p.thinking,
                &setup.config_options,
                setup.models.as_ref(),
                authoritative,
            );
            observe_thinking_levels(
                &mut p.thinking,
                &setup.config_options,
                &meta_covered,
                authoritative,
            );
            let previous_version = match &p.account {
                Some(ObservedAccount::SignedIn { version, .. }) => version.clone(),
                _ => None,
            };
            let effective_version = agent_version
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
                .or(previous_version);
            p.prompt_embedded_context = prompt_embedded_context;
            let models = build_models_with_runtime(
                &setup.config_options,
                setup.models.as_ref(),
                &p.thinking,
                p.default_model.as_deref(),
                authoritative,
                effective_version.as_deref(),
                p.prompt_embedded_context,
            );
            // A new session proves its commands again. The engine replays early advertisements
            // after this point, so a provider/version change cannot inherit stale capabilities.
            p.slash_commands.clear();
            p.models_observed_at = Some(crate::probe::checked_at_now());
            p.account = Some(ObservedAccount::SignedIn {
                models,
                version: effective_version,
                can_logout,
                email: p.email.clone(),
                plan: p.plan.clone(),
            });
        });
    }

    /// Record authoritative thinking levels observed for the currently selected model during a
    /// disposable catalog check (`session/set_config_option` on `"model"`), without changing the
    /// profile's remembered default model, and immediately refresh the signed-in model list.
    pub fn observe_catalog_thinking(&self, profile: &Path, options: &[Value]) {
        self.with(profile, |p| {
            let observed_version = match &p.account {
                Some(ObservedAccount::SignedIn { version, .. }) => version.clone(),
                _ => return,
            };
            let meta_covered = observe_meta_thinking_levels(&mut p.thinking, options, None, true);
            observe_thinking_levels(&mut p.thinking, options, &meta_covered, true);
            let next = build_models_with_runtime(
                options,
                None,
                &p.thinking,
                p.default_model.as_deref(),
                false,
                observed_version.as_deref(),
                p.prompt_embedded_context,
            );
            if let Some(ObservedAccount::SignedIn { models, .. }) = &mut p.account {
                *models = next;
                p.models_observed_at = Some(crate::probe::checked_at_now());
            }
        });
    }

    /// v1 `onConfigOptionsUpdated` for a live session (not a catalog probe): the models follow
    /// the session's list while the account is signed in.
    pub fn config_options_updated(&self, profile: &Path, options: &[Value]) {
        self.with(profile, |p| {
            let observed_version = match &p.account {
                Some(ObservedAccount::SignedIn { version, .. }) => version.clone(),
                _ => None,
            };
            let meta_covered = observe_meta_thinking_levels(&mut p.thinking, options, None, false);
            observe_thinking_levels(&mut p.thinking, options, &meta_covered, false);
            let next = build_models_with_runtime(
                options,
                None,
                &p.thinking,
                p.default_model.as_deref(),
                false,
                observed_version.as_deref(),
                p.prompt_embedded_context,
            );
            if let Some(ObservedAccount::SignedIn { models, .. }) = &mut p.account {
                *models = next;
                p.models_observed_at = Some(crate::probe::checked_at_now());
            }
        });
    }

    /// v1 `clearAccountMetadata` / `markSignedOut`: signed out, no models, nothing learned
    /// about the old account kept.
    pub fn sign_in_required(&self, profile: &Path) {
        self.with(profile, |p| {
            let next_generation = p.account_generation.wrapping_add(1);
            *p = Profile {
                account: Some(ObservedAccount::SignedOut),
                catalog: std::mem::take(&mut p.catalog),
                owner: p.owner,
                rerun: p.rerun,
                requeued_by: p.requeued_by,
                requeued_gone: p.requeued_gone,
                auth_config: std::mem::take(&mut p.auth_config),
                account_generation: next_generation,
                ..Profile::default()
            };
        });
        self.signed_out.notify_waiters();
    }

    /// Monotonic account generation for `profile` (incremented on sign-in, logout, auth config
    /// change, or external account switch detected by `agy login --status`).
    pub fn account_generation(&self, profile: &Path) -> u64 {
        self.profiles
            .lock()
            .expect("antigravity accounts")
            .get(profile)
            .map_or(0, |p| p.account_generation)
    }

    /// Record account identity observed from `agy login --status`.
    /// Returns `true` when the active account changed (e.g. external `agy logout && agy login`
    /// switched emails, or transitioned from `SignedOut` back to signed-in), so callers can
    /// recycle stale sessions and trigger a fresh model catalog check.
    pub fn observe_cli_login_status(
        &self,
        profile: &Path,
        status: super::antigravity_auth::AntigravityLoginStatus,
    ) -> bool {
        self.with(profile, |p| {
            let email_changed = match (&p.email, &status.email) {
                (Some(prev), Some(next)) => !prev.eq_ignore_ascii_case(next),
                _ => false,
            };
            let was_signed_out = p.account == Some(ObservedAccount::SignedOut);
            let identity_changed = email_changed || was_signed_out;
            if email_changed {
                forget_account(p);
                p.account_generation = p.account_generation.wrapping_add(1);
            } else if was_signed_out {
                p.account = None;
                if p.catalog != CatalogCheck::Running {
                    p.catalog = CatalogCheck::Idle;
                }
                p.account_generation = p.account_generation.wrapping_add(1);
            }
            p.email = status.email.clone();
            p.plan = status.plan.clone();
            if let Some(ObservedAccount::SignedIn { email, plan, .. }) = &mut p.account {
                *email = status.email;
                *plan = status.plan;
            }
            identity_changed
        })
        .unwrap_or(false)
    }

    /// Read the account and the provenance of its inventory under the same lock.
    pub(crate) fn observed_catalog(
        &self,
        profile: &Path,
    ) -> Option<(ObservedAccount, Option<String>, CatalogCheck)> {
        let profiles = self.profiles.lock().expect("antigravity accounts");
        let p = profiles.get(profile)?;
        Some((
            p.account.clone()?,
            p.models_observed_at.clone(),
            p.catalog.clone(),
        ))
    }

    /// What sessions of this profile showed; None before any session.
    pub fn observed(&self, profile: &Path) -> Option<ObservedAccount> {
        self.profiles
            .lock()
            .expect("antigravity accounts")
            .get(profile)
            .and_then(|p| p.account.clone())
    }

    /// Drop every cached observation, auth config, and run lock for a deleted instance's profile,
    /// waking any in-flight catalog check so it ends without reviving the deleted account's state.
    pub fn remove_profile(&self, profile: &Path) {
        self.profiles
            .lock()
            .expect("antigravity accounts")
            .remove(profile);
        self.runs
            .lock()
            .expect("antigravity accounts")
            .remove(profile);
        self.takeovers.notify_waiters();
    }

    /// Record the profile's current auth configuration; when the auth mode or credentials change,
    /// forget any stale observed account and models so the next probe checks the new mode.
    pub fn sync_auth_config(
        &self,
        profile: &Path,
        auth: &super::antigravity_auth::AntigravityAuthConfig,
    ) {
        self.with(profile, |p| {
            if let Some(previous) = &p.auth_config
                && previous != auth
            {
                forget_account(p);
                p.email = None;
                p.plan = None;
                p.account_generation = p.account_generation.wrapping_add(1);
            }
            p.auth_config = Some(auth.clone());
        });
    }

    /// The profile's sign-in file changed outside a session (the GOAT 1 sign-in was adopted,
    /// [super::antigravity_goat1_sign_in]): forget the observed account and models so the next
    /// probe checks again.
    pub fn credentials_changed(&self, profile: &Path) {
        self.with(profile, |p| {
            forget_account(p);
            p.email = None;
            p.plan = None;
            p.account_generation = p.account_generation.wrapping_add(1);
        });
    }
}

/// Forget what sessions of a profile showed about its account; a running check keeps running.
fn forget_account(p: &mut Profile) {
    p.account = None;
    p.default_model = None;
    p.thinking.clear();
    p.slash_commands.clear();
    if p.catalog != CatalogCheck::Running {
        p.catalog = CatalogCheck::Idle;
    }
}

/// A signed-out observation ends a catalog check as soon as it starts (the check treats it as
/// the session's sign-in request), so a refresh drops it first.
fn forget_signed_out(p: &mut Profile) {
    if p.account == Some(ObservedAccount::SignedOut) {
        p.account = None;
    }
}

fn str_of<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn is_select(option: &Value) -> bool {
    str_of(option, "type") == Some("select")
}

/// `option.id === "model" || option.category === "model"`.
fn model_option(options: &[Value]) -> Option<&Value> {
    options
        .iter()
        .find(|o| str_of(o, "id") == Some("model") || str_of(o, "category") == Some("model"))
}

/// v1 `antigravityThinkingConfig`: the `thought_level` select, if any.
fn thinking_config(options: &[Value]) -> Option<&Value> {
    options
        .iter()
        .find(|o| crate::probe::models::is_thought_level_option(o) && is_select(o))
}

/// What a catalog check needs to probe per-model thinking levels via `session/set_config_option`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CatalogModelProbePlan {
    pub config_id: String,
    pub original_model: Option<String>,
    pub candidates: Vec<String>,
}

/// Active model slug reported by a session's `configOptions` model select, if any.
pub(crate) fn active_model_slug(options: &[Value]) -> Option<String> {
    let model = model_option(options).filter(|m| is_select(m))?;
    str_of(model, "currentValue")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

/// Models in `setup` that still need `session/set_config_option` probing to observe their
/// `thought_level` options: skips the already-active initial model and any model whose `_meta`
/// already advertised its thinking levels (or explicitly opted out).
pub(crate) fn catalog_model_probe_plan(setup: &SessionSetup) -> Option<CatalogModelProbePlan> {
    let model = model_option(&setup.config_options).filter(|m| is_select(m))?;
    let config_id = crate::wire::config_option_id(model)
        .map(str::trim)
        .filter(|id| !id.is_empty())?
        .to_owned();
    let original_model = str_of(model, "currentValue")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned);
    let meta_covered = meta_observed_models(&setup.config_options, setup.models.as_ref());
    let mut seen = std::collections::HashSet::new();
    let mut candidates = Vec::new();
    for choice in flatten_select_choices(model) {
        if choice.value.trim().is_empty() || !seen.insert(choice.value.clone()) {
            continue;
        }
        if original_model.as_deref() == Some(choice.value.as_str())
            || meta_covered.contains(&choice.value)
        {
            continue;
        }
        candidates.push(choice.value);
    }
    Some(CatalogModelProbePlan {
        config_id,
        original_model,
        candidates,
    })
}

/// Build a `thought_level` select option from per-model `_meta` thinking metadata, if present.
/// Returns `None` when `_meta` does not describe thinking levels, `Some(None)` on explicit opt-out,
/// and `Some(Some(option))` when valid levels are advertised.
fn thinking_config_from_meta(
    template: Option<&Value>,
    meta: Option<&Value>,
) -> Option<Option<Value>> {
    let meta = meta.filter(|m| m.is_object())?;
    if meta.get("supportsReasoningEffort") == Some(&Value::Bool(false))
        || meta.get("supportsThoughtLevel") == Some(&Value::Bool(false))
    {
        return Some(None);
    }
    let levels = meta
        .get("reasoningEfforts")
        .or_else(|| meta.get("thoughtLevels"))
        .and_then(Value::as_array)?;
    let mut seen = std::collections::HashSet::new();
    let mut options = Vec::new();
    let mut default_entry: Option<String> = None;
    for level in levels {
        let Some(value) = level
            .get("value")
            .or_else(|| level.get("id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
        else {
            continue;
        };
        if !seen.insert(value.to_owned()) {
            continue;
        }
        let name = level
            .get("label")
            .or_else(|| level.get("name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .unwrap_or(value);
        let mut entry = serde_json::json!({
            "value": value,
            "name": name,
        });
        if let Some(description) = level
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|d| !d.is_empty())
        {
            entry["description"] = Value::String(description.to_owned());
        }
        if default_entry.is_none()
            && (level.get("default") == Some(&Value::Bool(true))
                || level.get("isDefault") == Some(&Value::Bool(true)))
        {
            default_entry = Some(value.to_owned());
        }
        options.push(entry);
    }
    if options.is_empty() {
        return None;
    }
    let explicit_current = meta
        .get("reasoningEffort")
        .or_else(|| meta.get("thoughtLevel"))
        .or_else(|| meta.get("defaultThoughtLevel"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| seen.contains(*v))
        .map(str::to_owned);
    let current = explicit_current.or(default_entry).unwrap_or_default();
    let mut built = template
        .filter(|t| t.is_object())
        .cloned()
        .unwrap_or_else(|| {
            serde_json::json!({
                "id": "thought_level",
                "name": "Thinking Level",
                "category": "thought_level",
                "type": "select",
            })
        });
    if let Some(object) = built.as_object_mut() {
        object.insert("type".into(), Value::String("select".into()));
        if !object
            .get("category")
            .and_then(Value::as_str)
            .is_some_and(|c| c == "thought_level" || c == "thinking")
        {
            object.insert("category".into(), Value::String("thought_level".into()));
        }
        object.insert("options".into(), Value::Array(options));
        object.insert("currentValue".into(), Value::String(current));
    }
    Some(Some(built))
}

fn model_choice_metas(option: &Value) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    for entry in option
        .get("options")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(value) = str_of(entry, "value").filter(|v| !v.trim().is_empty()) {
            if let Some(meta) = entry.get("_meta").filter(|m| m.is_object()) {
                out.push((value.to_owned(), meta.clone()));
            }
        } else if let Some(group) = entry.get("options").and_then(Value::as_array) {
            for choice in group {
                if let Some(value) = str_of(choice, "value").filter(|v| !v.trim().is_empty())
                    && let Some(meta) = choice.get("_meta").filter(|m| m.is_object())
                {
                    out.push((value.to_owned(), meta.clone()));
                }
            }
        }
    }
    out
}

fn meta_observed_models(
    options: &[Value],
    session_models: Option<&ModelState>,
) -> std::collections::HashSet<String> {
    let template = thinking_config(options);
    let mut covered = std::collections::HashSet::new();
    if let Some(model) = model_option(options).filter(|m| is_select(m)) {
        for (slug, meta) in model_choice_metas(model) {
            if thinking_config_from_meta(template, Some(&meta)).is_some() {
                covered.insert(slug);
            }
        }
    }
    if let Some(state) = session_models {
        for (id, _, meta) in &state.available {
            if !id.trim().is_empty() && thinking_config_from_meta(template, meta.as_ref()).is_some()
            {
                covered.insert(id.clone());
            }
        }
    }
    covered
}

fn observe_meta_thinking_levels(
    levels: &mut ThinkingLevels,
    options: &[Value],
    session_models: Option<&ModelState>,
    authoritative: bool,
) -> std::collections::HashSet<String> {
    let template = thinking_config(options);
    let mut covered = std::collections::HashSet::new();
    let mut apply = |slug: String, meta: &Value| {
        let Some(next) = thinking_config_from_meta(template, Some(meta)) else {
            return;
        };
        covered.insert(slug.clone());
        if authoritative {
            levels.insert(slug, next);
        } else if let Some(merged) = merge_live_thinking(levels.get(&slug), next) {
            levels.insert(slug, merged);
        }
    };
    if let Some(state) = session_models {
        for (id, _, meta) in &state.available {
            if !id.trim().is_empty()
                && let Some(meta) = meta.as_ref()
            {
                apply(id.clone(), meta);
            }
        }
    }
    if let Some(model) = model_option(options).filter(|m| is_select(m)) {
        for (slug, meta) in model_choice_metas(model) {
            apply(slug, &meta);
        }
    }
    covered
}

/// v1 `sessionModelSlug`.
fn session_model_slug(setup: &SessionSetup) -> Option<String> {
    match model_option(&setup.config_options) {
        Some(config) if is_select(config) => str_of(config, "currentValue").map(str::to_owned),
        _ => setup
            .models
            .as_ref()
            .map(|m| m.current_model_id.clone())
            .filter(|id| !id.is_empty()),
    }
}

fn select_option_values(config: &Value) -> Vec<String> {
    flatten_select_choices(config)
        .into_iter()
        .map(|c| c.value)
        .collect()
}

/// v1 `mergeLiveThinkingConfig`, extended so a previously unseen model (or one that previously
/// had no thinking option) learns its thinking levels from a live session, while a model that
/// already has an authoritative catalog default keeps that default `currentValue` if still valid.
fn merge_live_thinking(
    existing: Option<&Option<Value>>,
    next: Option<Value>,
) -> Option<Option<Value>> {
    let Some(next) = next else {
        return Some(None);
    };
    let Some(existing) = existing.and_then(Option::as_ref) else {
        return Some(Some(next));
    };
    let current = str_of(existing, "currentValue").unwrap_or_default();
    if select_option_values(&next).iter().any(|v| v == current) {
        let mut merged = next;
        merged["currentValue"] = Value::String(current.to_owned());
        Some(Some(merged))
    } else {
        Some(Some(next))
    }
}

/// v1 `observeThinkingLevels`. When the current model already advertised thinking levels in `_meta`
/// and `options` carries no top-level `thought_level` select, keep the `_meta` observation instead
/// of overwriting it with `None`.
fn observe_thinking_levels(
    levels: &mut ThinkingLevels,
    options: &[Value],
    meta_covered: &std::collections::HashSet<String>,
    authoritative: bool,
) {
    let Some(model) = model_option(options).filter(|m| is_select(m)) else {
        return;
    };
    let Some(current) = str_of(model, "currentValue").filter(|c| !c.is_empty()) else {
        return;
    };
    let next = thinking_config(options).cloned();
    if next.is_none() && meta_covered.contains(current) {
        return;
    }
    if authoritative {
        levels.insert(current.to_owned(), next);
        return;
    }
    if let Some(merged) = merge_live_thinking(levels.get(current), next) {
        levels.insert(current.to_owned(), merged);
    }
}

/// v1 `thinkingCapabilities`: the thinking select as the model's one option, else none.
fn thinking_capabilities(config: Option<&Value>) -> ModelCapabilities {
    let descriptor = config.and_then(|c| {
        acp_provider_option_descriptors(std::slice::from_ref(c), None)
            .into_iter()
            .next()
    });
    match descriptor {
        Some(d @ ProviderOptionDescriptor::Select { .. }) => create_model_capabilities(vec![d]),
        _ => empty_capabilities(),
    }
}

/// v1 `buildAntigravityModelsFromSession`.
pub fn build_models(
    config_options: &[Value],
    session_models: Option<&ModelState>,
    thinking: &ThinkingLevels,
    default_model: Option<&str>,
    authoritative: bool,
) -> Vec<ServerProviderModel> {
    build_models_with_runtime(
        config_options,
        session_models,
        thinking,
        default_model,
        authoritative,
        None,
        false,
    )
}

/// Build the Antigravity model catalog with runtime-honest video input capabilities derived from
/// the handshake's `agent_version` and `prompt_embedded_context`.
pub fn build_models_with_runtime(
    config_options: &[Value],
    session_models: Option<&ModelState>,
    thinking: &ThinkingLevels,
    default_model: Option<&str>,
    authoritative: bool,
    agent_version: Option<&str>,
    prompt_embedded_context: bool,
) -> Vec<ServerProviderModel> {
    let config = model_option(config_options);
    let current = match config {
        Some(c) if is_select(c) => str_of(c, "currentValue").map(str::to_owned),
        _ => session_models.map(|m| m.current_model_id.clone()),
    };
    let entries: Vec<(String, String)> = match config {
        Some(c) if is_select(c) => flatten_select_choices(c)
            .into_iter()
            .map(|choice| (choice.value, choice.name))
            .collect(),
        None => session_models
            .map(|m| {
                m.available
                    .iter()
                    .map(|(id, name, _)| (id.clone(), name.clone()))
                    .collect()
            })
            .unwrap_or_default(),
        Some(_) => Vec::new(),
    };
    let default = match default_model {
        Some(wanted) if entries.iter().any(|(value, _)| value == wanted) => Some(wanted.to_owned()),
        Some(_) => current.clone(),
        None if authoritative => current.clone(),
        None => None,
    };
    let current_thinking = thinking_config(config_options);
    let mut seen = std::collections::HashSet::new();
    let mut names = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (value, name) in entries {
        if value.trim().is_empty() || !seen.insert(value.clone()) {
            continue;
        }
        let base = if name.trim().is_empty() {
            value.clone()
        } else {
            name
        };
        // The agent can list two IDs under one name; label the later ones apart.
        let shown = if names.contains(&base) {
            format!("{base} ({value})")
        } else {
            base.clone()
        };
        names.insert(base);
        let observed = if authoritative && Some(&value) == current.as_ref() {
            current_thinking.or_else(|| thinking.get(&value).and_then(Option::as_ref))
        } else {
            thinking.get(&value).and_then(Option::as_ref)
        };
        let is_default = default.as_deref() == Some(value.as_str());
        let mut capabilities = thinking_capabilities(observed);
        capabilities.video_input = super::antigravity_prompt::video_input_capabilities(
            agent_version,
            prompt_embedded_context,
            Some((value.as_str(), Some(shown.as_str()))),
            cfg!(windows),
        );
        capabilities.context_window_tokens = crate::context_limits::model_limits(&value).max_tokens;
        capabilities.input_modalities = Some(goat2_contracts::ModelInputModalities {
            image: Some(true),
            audio: None,
            video: capabilities.video_input.is_some().then_some(true),
            pdf: None,
        });
        capabilities.supports_reasoning = capabilities
            .option_descriptors
            .as_ref()
            .is_some_and(|d| !d.is_empty())
            .then_some(true);
        out.push(ServerProviderModel {
            slug: value,
            name: shown,
            short_name: None,
            sub_provider: None,
            aliases: is_default.then(|| vec![ANTIGRAVITY_DEFAULT_MODEL.to_owned()]),
            badge: None,
            is_custom: false,
            is_default: is_default.then_some(true),
            is_legacy: None,
            supports_text_generation: None,
            capabilities: Some(capabilities),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// An adopted GOAT 1 sign-in makes an earlier "Sign in" of the profile stale: it is forgotten
    /// so the next probe checks again; other profiles keep theirs.
    #[test]
    fn changed_credentials_forget_a_signed_out_observation() {
        let accounts = AntigravityAccounts::default();
        let a = Path::new("/profile-a");
        let b = Path::new("/profile-b");
        accounts.sign_in_required(a);
        accounts.sign_in_required(b);
        assert_eq!(accounts.observed(a), Some(ObservedAccount::SignedOut));
        accounts.credentials_changed(a);
        assert_eq!(accounts.observed(a), None);
        assert_eq!(accounts.observed(b), Some(ObservedAccount::SignedOut));
    }

    #[test]
    fn command_updates_are_isolated_and_empty_updates_notify() {
        let accounts = AntigravityAccounts::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&seen);
        accounts.on_change(Arc::new(move |id| {
            captured.lock().unwrap().push(id.to_owned())
        }));
        let a = Path::new("/profile-a");
        let b = Path::new("/profile-b");
        accounts.set_commands(
            a,
            "a",
            &[json!({"name":"compact","input":{"hint":"notes"}})],
        );
        accounts.set_commands(b, "b", &[json!({"name":"review"})]);
        assert_eq!(accounts.commands(a)[0].name, "compact");
        assert_eq!(
            accounts.commands(a)[0].input.as_ref().unwrap().hint,
            "notes"
        );
        accounts.set_commands(a, "a", &[]);
        assert!(accounts.commands(a).is_empty());
        assert_eq!(accounts.commands(b)[0].name, "review");
        assert_eq!(*seen.lock().unwrap(), ["a", "b", "a"]);
        accounts.set_commands(a, "a", &[json!({"name":"compact"})]);
        accounts.session_started(a, &SessionSetup::default(), false, Some("1.6.0"));
        assert!(accounts.commands(a).is_empty());
        assert_eq!(accounts.commands(b)[0].name, "review");
    }

    fn model_select(current: &str, choices: &[(&str, &str)]) -> Value {
        json!({"id": "model", "category": "model", "type": "select", "currentValue": current,
               "options": choices.iter().map(|(v, n)| json!({"value": v, "name": n})).collect::<Vec<_>>()})
    }

    /// v1 AntigravityProvider.models.test.ts: duplicate names are told apart, blank and repeated
    /// ids dropped, the default aliased.
    #[test]
    fn models_follow_v1_naming_and_default() {
        let options = [model_select(
            "b",
            &[
                ("a", "Gemini"),
                ("b", "Gemini"),
                ("", "Blank"),
                ("a", "Again"),
                ("c", ""),
            ],
        )];
        let models = build_models(&options, None, &HashMap::new(), None, true);
        let shown: Vec<(&str, &str)> = models
            .iter()
            .map(|m| (m.slug.as_str(), m.name.as_str()))
            .collect();
        assert_eq!(shown, [("a", "Gemini"), ("b", "Gemini (b)"), ("c", "c")]);
        assert_eq!(models[1].is_default, Some(true));
        assert_eq!(
            models[1].aliases.as_deref(),
            Some(&[ANTIGRAVITY_DEFAULT_MODEL.to_owned()][..])
        );
        // A remembered default the list still offers wins; a live list without one names none.
        let models = build_models(&options, None, &HashMap::new(), Some("c"), false);
        assert_eq!(
            models
                .iter()
                .find(|m| m.is_default == Some(true))
                .unwrap()
                .slug,
            "c"
        );
        assert!(
            build_models(&options, None, &HashMap::new(), None, false)
                .iter()
                .all(|m| m.is_default.is_none())
        );
    }

    /// Without a model option the session's `models` list the choices (v1 availableModels).
    #[test]
    fn models_fall_back_to_the_session_model_list() {
        let state = ModelState {
            current_model_id: "y".into(),
            available: vec![
                ("x".into(), "X".into(), None),
                ("y".into(), "Y".into(), None),
            ],
        };
        let models = build_models(&[], Some(&state), &HashMap::new(), None, true);
        assert_eq!(models.len(), 2);
        assert_eq!(models[1].is_default, Some(true));
    }

    /// v1 onConfigOptionsUpdated only updates a signed-in account; a sign-in request clears what
    /// the old account showed (markSignedOut).
    #[test]
    fn live_lists_need_a_signed_in_account() {
        let accounts = AntigravityAccounts::default();
        let profile = Path::new("/p");
        accounts.config_options_updated(profile, &[model_select("a", &[("a", "A")])]);
        assert_eq!(accounts.observed(profile), None);
        let setup = SessionSetup {
            config_options: vec![model_select("a", &[("a", "A")])],
            ..SessionSetup::default()
        };
        accounts.session_started(profile, &setup, false, Some("1.5.15"));
        accounts.config_options_updated(profile, &[model_select("a", &[("a", "A"), ("b", "B")])]);
        match accounts.observed(profile) {
            Some(ObservedAccount::SignedIn {
                models,
                version,
                can_logout,
                ..
            }) => {
                assert_eq!(models.len(), 2);
                assert_eq!(version.as_deref(), Some("1.5.15"));
                assert!(!can_logout);
            }
            other => panic!("{other:?}"),
        }
        accounts.sign_in_required(profile);
        assert_eq!(accounts.observed(profile), Some(ObservedAccount::SignedOut));
        assert_eq!(accounts.observed(Path::new("/other")), None);
    }

    /// A sign-in's recheck forgets the account and holds the catalog check, so a probe meanwhile
    /// does not claim a second one; it is claimable again only after it ends (and fails).
    #[test]
    fn a_recheck_claims_the_catalog_check() {
        let accounts = AntigravityAccounts::default();
        let profile = Path::new("/p");
        accounts.sign_in_required(profile);
        let first = accounts.begin_catalog(profile).expect("idle check is due");
        assert_eq!(accounts.end_catalog(profile, first, Ok(())), None);
        let claim = accounts.recheck(profile).expect("kept");
        assert_eq!(accounts.observed(profile), None);
        assert_eq!(accounts.catalog(profile), CatalogCheck::Running);
        assert_eq!(accounts.begin_catalog(profile), None);
        assert_eq!(accounts.end_catalog(profile, claim, Ok(())), None);
        assert_eq!(accounts.catalog(profile), CatalogCheck::Done);
        assert_eq!(accounts.begin_catalog(profile), None);
    }

    /// A sign-in request wakes whoever waits for one (the catalog check).
    #[tokio::test]
    async fn a_sign_in_request_wakes_the_catalog_check() {
        let accounts = AntigravityAccounts::default();
        let wake = accounts.signed_out_wake();
        let woken = wake.notified();
        tokio::pin!(woken);
        woken.as_mut().enable();
        accounts.sign_in_required(Path::new("/p"));
        woken.await;
    }

    /// Review of b4bc3af362 (LOW 2): a sign-in's check takes over the running claim; the older
    /// check's end neither marks it done nor takes the refresh queued meanwhile. The sign-in's end
    /// hands that refresh's run a fresh claim, for which the sign-in's claim is stale.
    #[test]
    fn a_stale_check_end_leaves_the_sign_in_check_alone() {
        let accounts = AntigravityAccounts::default();
        let p = Path::new("/p");
        let background = accounts.request_catalog(p).expect("starts");
        assert_eq!(accounts.request_catalog(p), None); // a refresh queued behind it
        let sign_in = accounts.recheck(p).expect("kept"); // the sign-in's check takes over
        assert_eq!(accounts.end_catalog(p, background, Ok(())), None); // stale: no effect
        assert_eq!(accounts.catalog(p), CatalogCheck::Running);
        // The sign-in's end runs the queued refresh.
        let rerun = accounts.end_catalog(p, sign_in, Ok(())).expect("queued");
        assert_ne!(rerun, sign_in);
        for stale in [background, sign_in] {
            assert_eq!(accounts.end_catalog(p, stale, Ok(())), None);
        }
        assert_eq!(accounts.catalog(p), CatalogCheck::Running);
        assert_eq!(accounts.end_catalog(p, rerun, Ok(())), None);
        assert_eq!(accounts.catalog(p), CatalogCheck::Done);
    }

    /// The runs a hold's rerun started, and a hold whose rerun records them.
    fn hold_on(
        accounts: &AntigravityAccounts,
        p: &Path,
        claim: CatalogClaim,
    ) -> (CatalogHold, Arc<Mutex<Vec<CatalogClaim>>>) {
        let reruns = Arc::new(Mutex::new(Vec::new()));
        let sink = reruns.clone();
        let rerun: CatalogRerun = Box::new(move |c| sink.lock().unwrap().push(c));
        let hold = accounts.hold(p.to_path_buf(), "antigravity".into(), claim, rerun);
        (hold, reruns)
    }

    /// A task holding `hold` (parked until aborted), aborted the way a sign-in's cancel, logout or
    /// timeout aborts it; returns once the task and its hold are dropped.
    async fn abort_holder(hold: CatalogHold) {
        let (started, running) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _hold = hold;
            let _ = started.send(());
            std::future::pending::<()>().await;
        });
        running.await.unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
    }

    /// Review 2 of refresh_models (P2): a sign-in aborted while its recheck ran leaves no check
    /// running under a dead claim; the next refresh starts one, and the host hears the row changed.
    #[tokio::test]
    async fn an_aborted_recheck_gives_the_check_up() {
        let accounts = AntigravityAccounts::default();
        let heard = Arc::new(Mutex::new(Vec::new()));
        let sink = heard.clone();
        accounts.on_change(Arc::new(move |id: &str| {
            sink.lock().unwrap().push(id.to_owned())
        }));
        let p = Path::new("/p");
        let claim = accounts.recheck(p).expect("kept");
        let (hold, reruns) = hold_on(&accounts, p, claim);
        abort_holder(hold).await;
        assert_eq!(accounts.catalog(p), CatalogCheck::Idle);
        assert_eq!(*heard.lock().unwrap(), ["antigravity"]);
        assert!(reruns.lock().unwrap().is_empty());
        assert!(accounts.request_catalog(p).is_some());
    }

    /// Review 2 of refresh_models (P2): a sign-in took the check over from a background check with
    /// a refresh queued, then was aborted: the queued refresh starts (held by a fresh claim), the
    /// stale ends of the background check and the aborted sign-in change nothing, and once that
    /// run ends a refresh starts another check.
    #[tokio::test]
    async fn an_aborted_takeover_starts_the_queued_refresh() {
        let accounts = AntigravityAccounts::default();
        let p = Path::new("/p");
        let background = accounts.request_catalog(p).expect("starts");
        assert_eq!(accounts.request_catalog(p), None); // a refresh queued behind it
        let sign_in = accounts.recheck(p).expect("kept");
        let (hold, reruns) = hold_on(&accounts, p, sign_in);
        abort_holder(hold).await;
        let started = reruns.lock().unwrap().clone();
        let [next] = started[..] else {
            panic!("{started:?}")
        };
        assert_ne!(next, sign_in);
        for stale in [background, sign_in] {
            assert_eq!(accounts.end_catalog(p, stale, Ok(())), None);
        }
        assert_eq!(accounts.catalog(p), CatalogCheck::Running);
        let (mut rerun, _) = hold_on(&accounts, p, next);
        assert!(rerun.start_run().await);
        rerun.end(Err("failed".into()));
        assert!(matches!(accounts.catalog(p), CatalogCheck::Failed { .. }));
        assert!(accounts.request_catalog(p).is_some());
    }

    /// An aborted holder whose claim a newer one took over leaves the newer check alone: the
    /// refresh queued before the takeover is neither started nor consumed by the stale drop, and
    /// runs when the newer check ends (pool review of 58fbfdc75a, P2: queued before the abort).
    #[tokio::test]
    async fn an_aborted_stale_holder_changes_nothing() {
        let accounts = AntigravityAccounts::default();
        let p = Path::new("/p");
        let background = accounts.request_catalog(p).expect("starts");
        let (hold, reruns) = hold_on(&accounts, p, background);
        assert_eq!(accounts.request_catalog(p), None); // a refresh queued behind it
        let sign_in = accounts.recheck(p).expect("kept");
        abort_holder(hold).await;
        assert!(reruns.lock().unwrap().is_empty());
        assert_eq!(accounts.catalog(p), CatalogCheck::Running);
        let rerun = accounts
            .end_catalog(p, sign_in, Ok(()))
            .expect("still queued");
        assert_ne!(rerun, sign_in);
        assert_eq!(accounts.end_catalog(p, rerun, Ok(())), None);
        assert_eq!(accounts.catalog(p), CatalogCheck::Done);
    }

    /// Pool review of 5bb8359c74 (P2): a refresh queued behind a check is handed to a rerun when
    /// the check ends; a sign-in takes the check over before that rerun starts and is then
    /// cancelled. The refresh was never run, so it still starts after the cancel: exactly one
    /// run, held by a fresh claim, and the superseded rerun starts nothing.
    #[tokio::test]
    async fn a_takeover_before_the_rerun_starts_keeps_the_refresh() {
        let accounts = AntigravityAccounts::default();
        let p = Path::new("/p");
        let background = accounts.request_catalog(p).expect("starts");
        assert_eq!(accounts.request_catalog(p), None); // a refresh queued behind it
        let (hold, handed) = hold_on(&accounts, p, background);
        hold.end(Ok(()));
        let [rerun] = handed.lock().unwrap()[..] else {
            panic!("the queued refresh is handed to a rerun")
        };
        let sign_in = accounts.recheck(p).expect("kept"); // before the rerun's first step
        let (mut superseded, _) = hold_on(&accounts, p, rerun);
        assert!(
            !superseded.start_run().await,
            "the superseded rerun must not start"
        );
        drop(superseded);
        let (hold, reruns) = hold_on(&accounts, p, sign_in);
        abort_holder(hold).await; // the sign-in is cancelled
        let started = reruns.lock().unwrap().clone();
        let [next] = started[..] else {
            panic!(
                "the refresh was lost: {started:?}, check {:?}",
                accounts.catalog(p)
            )
        };
        assert!(next != rerun && next != sign_in);
        let (mut run, again) = hold_on(&accounts, p, next);
        assert!(run.start_run().await);
        run.end(Ok(()));
        assert!(again.lock().unwrap().is_empty(), "exactly one run");
        assert_eq!(accounts.catalog(p), CatalogCheck::Done);
    }

    /// Pool review of 1500c128bc (P2, finding 1): a sign-in takes over a queued refresh's live
    /// run, so that refresh is queued again; a new refresh arrives; then the superseded run
    /// ends. Its end drops only its own requeued copy: the new refresh still runs once.
    #[test]
    fn a_refresh_after_a_takeover_survives_the_stale_run_end() {
        let accounts = AntigravityAccounts::default();
        let p = Path::new("/p");
        let background = accounts.request_catalog(p).expect("starts");
        assert_eq!(accounts.request_catalog(p), None); // a refresh queued behind it
        let live = accounts
            .end_catalog(p, background, Ok(()))
            .expect("its run");
        let sign_in = accounts.recheck(p).expect("kept"); // takes the live run over
        assert_eq!(accounts.request_catalog(p), None); // a newer refresh
        assert_eq!(accounts.end_catalog(p, live, Ok(())), None); // the stale run still ends
        let next = accounts
            .end_catalog(p, sign_in, Ok(()))
            .expect("the newer refresh was lost");
        assert_eq!(
            accounts.end_catalog(p, next, Ok(())),
            None,
            "exactly one run"
        );
        assert_eq!(accounts.catalog(p), CatalogCheck::Done);
    }

    /// Lane-cc-01 review of 002fa79609 (P2): a queued refresh's live run holds the profile and has
    /// finished its session but not ended; a sign-in takes it over and is cancelled before its
    /// run could start. The replacement waits for the superseded hold: if that run ends, its
    /// refresh ran and nothing more starts; if it is dropped without ending, the refresh is still
    /// owed and exactly one replacement starts, once the profile is free.
    #[tokio::test]
    async fn a_cancelled_takeover_of_a_live_rerun_runs_the_refresh_once() {
        for live_ends in [true, false] {
            let accounts = AntigravityAccounts::default();
            let p = Path::new("/p");
            let background = accounts.request_catalog(p).expect("starts");
            assert_eq!(accounts.request_catalog(p), None); // a refresh queued behind it
            let (hold, handed) = hold_on(&accounts, p, background);
            hold.end(Ok(()));
            let [live] = handed.lock().unwrap()[..] else {
                panic!("the queued refresh is handed to a rerun")
            };
            let (mut live_hold, live_reruns) = hold_on(&accounts, p, live);
            assert!(live_hold.start_run().await); // holds the profile; its session finishes
            let sign_in = accounts.recheck(p).expect("kept"); // takes the live run over
            let (hold, sign_in_reruns) = hold_on(&accounts, p, sign_in);
            abort_holder(hold).await; // the sign-in is cancelled before its run starts
            if live_ends {
                live_hold.end(Ok(()));
            } else {
                abort_holder(live_hold).await;
            }
            let mut started = sign_in_reruns.lock().unwrap().clone();
            started.extend(live_reruns.lock().unwrap().iter().copied());
            if live_ends {
                assert!(
                    started.is_empty(),
                    "the refresh ran twice: catalog runs started after it ended: {started:?}"
                );
                assert_eq!(accounts.catalog(p), CatalogCheck::Idle);
                continue;
            }
            let [next] = started[..] else {
                panic!("the owed refresh was lost: {started:?}")
            };
            let (mut run, again) = hold_on(&accounts, p, next);
            assert!(run.start_run().await);
            run.end(Ok(()));
            assert!(again.lock().unwrap().is_empty(), "exactly one run");
            assert_eq!(accounts.catalog(p), CatalogCheck::Done);
        }
    }

    /// Review of b4bc3af362 (LOW 3): a new profile past the bound evicts an idle profile, never a
    /// running check.
    #[test]
    fn the_profile_bound_keeps_running_checks() {
        let accounts = AntigravityAccounts::default();
        let running: Vec<PathBuf> = (0..MAX_PROFILES - 1)
            .map(|i| PathBuf::from(format!("/r{i}")))
            .collect();
        for p in &running {
            assert!(accounts.request_catalog(p).is_some());
        }
        accounts.sign_in_required(Path::new("/idle"));
        accounts.sign_in_required(Path::new("/new"));
        for p in &running {
            assert_eq!(
                accounts.catalog(p),
                CatalogCheck::Running,
                "{}",
                p.display()
            );
        }
        assert_eq!(accounts.observed(Path::new("/idle")), None);
        assert_eq!(
            accounts.observed(Path::new("/new")),
            Some(ObservedAccount::SignedOut)
        );
        assert_eq!(accounts.profiles.lock().unwrap().len(), MAX_PROFILES);
        // Every kept profile now runs a check: a further new profile is refused, not kept.
        assert!(accounts.request_catalog(Path::new("/new")).is_some());
        assert_eq!(accounts.request_catalog(Path::new("/more")), None);
        assert_eq!(accounts.recheck(Path::new("/more")), None);
        assert_eq!(accounts.profiles.lock().unwrap().len(), MAX_PROFILES);
        assert_eq!(accounts.catalog(Path::new("/r0")), CatalogCheck::Running);
    }

    /// Review P1: `sign_in_required` and `recheck` preserve `auth_config`, so switching auth modes
    /// afterward via `sync_auth_config` invalidates the stale `SignedOut`/`SignedIn` cache cleanly.
    #[test]
    fn sync_auth_config_invalidates_after_sign_in_required_and_recheck() {
        use super::super::antigravity_auth::{AntigravityAuthConfig, AntigravityAuthMethod};

        let accounts = AntigravityAccounts::default();
        let profile = Path::new("/profile-switch");
        let personal = AntigravityAuthConfig::default();
        let gemini_key = AntigravityAuthConfig {
            auth_method: AntigravityAuthMethod::GeminiApiKey,
            api_key: "AIza-test-key".into(),
            ..Default::default()
        };
        let agent_platform = AntigravityAuthConfig {
            auth_method: AntigravityAuthMethod::AgentPlatform,
            api_key: "AIza-platform-key".into(),
            gcp_project: "proj-1".into(),
            gcp_location: "us-central1".into(),
            ..Default::default()
        };

        // 1. After sign_in_required on oauth-personal, switching to gemini-api-key invalidates SignedOut.
        accounts.sync_auth_config(profile, &personal);
        accounts.session_started(profile, &SessionSetup::default(), false, Some("1.5.2"));
        accounts.sign_in_required(profile);
        assert_eq!(accounts.observed(profile), Some(ObservedAccount::SignedOut));

        accounts.sync_auth_config(profile, &gemini_key);
        assert_eq!(
            accounts.observed(profile),
            None,
            "switching auth mode after sign_in_required must clear stale SignedOut state"
        );

        // 2. After recheck + session_started on gemini-api-key, switching to agent-platform invalidates SignedIn.
        let claim = accounts.recheck(profile).expect("recheck claim");
        accounts.session_started(profile, &SessionSetup::default(), false, Some("1.5.2"));
        assert!(accounts.end_catalog(profile, claim, Ok(())).is_none());
        assert!(matches!(
            accounts.observed(profile),
            Some(ObservedAccount::SignedIn { .. })
        ));

        accounts.sync_auth_config(profile, &agent_platform);
        assert_eq!(
            accounts.observed(profile),
            None,
            "switching auth mode after recheck must clear stale SignedIn state"
        );
        assert_eq!(accounts.catalog(profile), CatalogCheck::Idle);
    }

    fn thought_select(current: &str, levels: &[(&str, &str)]) -> Value {
        json!({
            "id": "thought_level",
            "name": "Thinking Level",
            "category": "thought_level",
            "type": "select",
            "currentValue": current,
            "options": levels.iter().map(|(v, n)| json!({"value": v, "name": n})).collect::<Vec<_>>()
        })
    }

    fn reasoning_descriptor(model: &ServerProviderModel) -> Option<&ProviderOptionDescriptor> {
        model
            .capabilities
            .as_ref()?
            .option_descriptors
            .as_ref()?
            .iter()
            .find(|d| {
                matches!(
                    d,
                    ProviderOptionDescriptor::Select {
                        role: Some(goat2_contracts::ProviderOptionRole::Reasoning),
                        ..
                    }
                )
            })
    }

    #[test]
    fn catalog_probe_plan_skips_initial_and_meta_covered_models() {
        let model_opt = json!({
            "id": "model",
            "category": "model",
            "type": "select",
            "currentValue": "gemini-4-neon",
            "options": [
                {"value": "gemini-4-neon", "name": "Gemini 4 Neon"},
                {
                    "value": "gemini-4-carbon",
                    "name": "Gemini 4 Carbon",
                    "_meta": {
                        "reasoningEfforts": [
                            {"value": "low", "label": "Low"},
                            {"value": "high", "label": "High"}
                        ],
                        "reasoningEffort": "high"
                    }
                },
                {
                    "value": "gemini-4-lite",
                    "name": "Gemini 4 Lite",
                    "_meta": {"supportsReasoningEffort": false}
                },
                {"value": "gemini-4-hydrogen", "name": "Gemini 4 Hydrogen"},
                {"value": "orchestrator-neon", "name": "Orchestrator (Neon)"},
                {"value": "gemini-4-hydrogen", "name": "Duplicate"}
            ]
        });
        let setup = SessionSetup {
            config_options: vec![
                model_opt,
                thought_select("high", &[("low", "Low"), ("high", "High")]),
            ],
            ..SessionSetup::default()
        };
        let plan = catalog_model_probe_plan(&setup).expect("probe plan");
        assert_eq!(plan.config_id, "model");
        assert_eq!(plan.original_model.as_deref(), Some("gemini-4-neon"));
        assert_eq!(
            plan.candidates,
            vec!["gemini-4-hydrogen", "orchestrator-neon"]
        );
    }

    #[test]
    fn observe_catalog_thinking_preserves_default_and_handles_no_thinking_and_signed_out() {
        let accounts = AntigravityAccounts::default();
        let profile = Path::new("/antigravity-catalog");
        let choices = [
            ("gemini-4-neon", "Gemini 4 Neon"),
            ("gemini-4-carbon", "Gemini 4 Carbon"),
            ("gemini-4-lite", "Gemini 4 Lite"),
        ];
        let initial = SessionSetup {
            config_options: vec![
                model_select("gemini-4-neon", &choices),
                thought_select(
                    "high",
                    &[("low", "Low"), ("medium", "Medium"), ("high", "High")],
                ),
            ],
            ..SessionSetup::default()
        };
        accounts.session_started(profile, &initial, false, Some("1.6.0"));

        // Probing carbon records its distinct levels while keeping neon as default.
        accounts.observe_catalog_thinking(
            profile,
            &[
                model_select("gemini-4-carbon", &choices),
                thought_select("medium", &[("low", "Low"), ("medium", "Medium")]),
            ],
        );
        // Probing lite records explicit absence of thinking levels.
        accounts.observe_catalog_thinking(profile, &[model_select("gemini-4-lite", &choices)]);

        let Some(ObservedAccount::SignedIn { models, .. }) = accounts.observed(profile) else {
            panic!("expected SignedIn");
        };
        assert_eq!(models.len(), 3);
        assert_eq!(models[0].slug, "gemini-4-neon");
        assert_eq!(models[0].is_default, Some(true));
        assert_eq!(models[1].is_default, None);
        assert_eq!(models[2].is_default, None);

        match reasoning_descriptor(&models[0]) {
            Some(ProviderOptionDescriptor::Select {
                id,
                current_value,
                options,
                ..
            }) => {
                assert_eq!(id, "thought_level");
                assert_eq!(current_value.as_deref(), Some("high"));
                assert_eq!(options.len(), 3);
            }
            other => panic!("neon reasoning: {other:?}"),
        }
        match reasoning_descriptor(&models[1]) {
            Some(ProviderOptionDescriptor::Select {
                id,
                current_value,
                options,
                ..
            }) => {
                assert_eq!(id, "thought_level");
                assert_eq!(current_value.as_deref(), Some("medium"));
                assert_eq!(options.len(), 2);
            }
            other => panic!("carbon reasoning: {other:?}"),
        }
        assert!(reasoning_descriptor(&models[2]).is_none());

        // After sign-out, a late observe_catalog_thinking must not revive SignedIn state.
        accounts.sign_in_required(profile);
        accounts.observe_catalog_thinking(
            profile,
            &[
                model_select("gemini-4-carbon", &choices),
                thought_select("medium", &[("low", "Low"), ("medium", "Medium")]),
            ],
        );
        assert_eq!(accounts.observed(profile), Some(ObservedAccount::SignedOut));
    }

    #[test]
    fn meta_thinking_levels_populate_from_config_options_and_session_models() {
        let accounts = AntigravityAccounts::default();
        let profile = Path::new("/antigravity-meta");
        let setup = SessionSetup {
            config_options: vec![
                json!({
                    "id": "model",
                    "category": "model",
                    "type": "select",
                    "currentValue": "gemini-4-neon",
                    "options": [
                        {"value": "gemini-4-neon", "name": "Gemini 4 Neon"},
                        {
                            "value": "gemini-4-carbon",
                            "name": "Gemini 4 Carbon",
                            "_meta": {
                                "thoughtLevels": [
                                    {"value": "low", "name": "Low"},
                                    {"value": "high", "name": "High"}
                                ],
                                "thoughtLevel": "low"
                            }
                        },
                        {
                            "value": "gemini-4-lite",
                            "name": "Gemini 4 Lite",
                            "_meta": {"supportsThoughtLevel": false}
                        }
                    ]
                }),
                thought_select("high", &[("low", "Low"), ("high", "High")]),
            ],
            ..SessionSetup::default()
        };
        accounts.session_started(profile, &setup, false, Some("1.6.1"));
        let Some(ObservedAccount::SignedIn { models, .. }) = accounts.observed(profile) else {
            panic!("expected SignedIn");
        };
        assert_eq!(models.len(), 3);
        match reasoning_descriptor(&models[1]) {
            Some(ProviderOptionDescriptor::Select {
                id,
                current_value,
                options,
                ..
            }) => {
                assert_eq!(id, "thought_level");
                assert_eq!(current_value.as_deref(), Some("low"));
                let ids: Vec<&str> = options.iter().map(|o| o.id.as_str()).collect();
                assert_eq!(ids, ["low", "high"]);
            }
            other => panic!("carbon meta reasoning: {other:?}"),
        }
        assert!(reasoning_descriptor(&models[2]).is_none());

        // Also works when the current model in `config_options` advertises `_meta` thinking levels
        // without a top-level `thought_level` select (must not be overwritten with `None`).
        let profile_current_meta = Path::new("/antigravity-current-meta");
        let setup_current_meta = SessionSetup {
            config_options: vec![json!({
                "id": "model",
                "category": "model",
                "type": "select",
                "currentValue": "gemini-4-neon",
                "options": [
                    {
                        "value": "gemini-4-neon",
                        "name": "Gemini 4 Neon",
                        "_meta": {
                            "reasoningEfforts": [
                                {"value": "low", "label": "Low"},
                                {"value": "high", "label": "High"}
                            ],
                            "reasoningEffort": "high"
                        }
                    }
                ]
            })],
            ..SessionSetup::default()
        };
        accounts.session_started(
            profile_current_meta,
            &setup_current_meta,
            false,
            Some("1.6.1"),
        );
        let Some(ObservedAccount::SignedIn { models, .. }) =
            accounts.observed(profile_current_meta)
        else {
            panic!("expected SignedIn");
        };
        match reasoning_descriptor(&models[0]) {
            Some(ProviderOptionDescriptor::Select {
                id,
                current_value,
                options,
                ..
            }) => {
                assert_eq!(id, "thought_level");
                assert_eq!(current_value.as_deref(), Some("high"));
                assert_eq!(options.len(), 2);
            }
            other => panic!("current model _meta reasoning must be preserved: {other:?}"),
        }

        // Also works via setup.models (unstable availableModels._meta) without a model config option.
        let profile_models = Path::new("/antigravity-session-models");
        let setup_models = SessionSetup {
            models: Some(ModelState {
                current_model_id: "m1".into(),
                available: vec![
                    (
                        "m1".into(),
                        "Model 1".into(),
                        Some(json!({
                            "reasoningEfforts": [{"value": "low"}, {"value": "high", "default": true}]
                        })),
                    ),
                    (
                        "m2".into(),
                        "Model 2".into(),
                        Some(json!({"supportsReasoningEffort": false})),
                    ),
                ],
            }),
            ..SessionSetup::default()
        };
        accounts.session_started(profile_models, &setup_models, false, Some("1.6.1"));
        let Some(ObservedAccount::SignedIn { models, .. }) = accounts.observed(profile_models)
        else {
            panic!("expected SignedIn");
        };
        match reasoning_descriptor(&models[0]) {
            Some(ProviderOptionDescriptor::Select {
                id,
                current_value,
                options,
                ..
            }) => {
                assert_eq!(id, "thought_level");
                assert_eq!(current_value.as_deref(), Some("high"));
                assert_eq!(options.len(), 2);
            }
            other => panic!("m1 meta reasoning: {other:?}"),
        }
        assert!(reasoning_descriptor(&models[1]).is_none());
    }

    #[test]
    fn live_config_update_learns_unseen_model_while_preserving_known_default() {
        let accounts = AntigravityAccounts::default();
        let profile = Path::new("/antigravity-live");
        let choices = [
            ("gemini-4-neon", "Gemini 4 Neon"),
            ("gemini-4-carbon", "Gemini 4 Carbon"),
        ];
        let initial = SessionSetup {
            config_options: vec![
                model_select("gemini-4-neon", &choices),
                thought_select("high", &[("low", "Low"), ("high", "High")]),
            ],
            ..SessionSetup::default()
        };
        accounts.session_started(profile, &initial, false, Some("1.6.0"));

        // Live session changes neon's effort to "low": catalog default must stay "high".
        accounts.config_options_updated(
            profile,
            &[
                model_select("gemini-4-neon", &choices),
                thought_select("low", &[("low", "Low"), ("high", "High")]),
            ],
        );
        // Live session switches to previously unseen carbon: carbon learns its thinking selector.
        accounts.config_options_updated(
            profile,
            &[
                model_select("gemini-4-carbon", &choices),
                thought_select(
                    "medium",
                    &[("low", "Low"), ("medium", "Medium"), ("high", "High")],
                ),
            ],
        );

        let Some(ObservedAccount::SignedIn { models, .. }) = accounts.observed(profile) else {
            panic!("expected SignedIn");
        };
        match reasoning_descriptor(&models[0]) {
            Some(ProviderOptionDescriptor::Select { current_value, .. }) => {
                assert_eq!(current_value.as_deref(), Some("high"));
            }
            other => panic!("neon default must be preserved: {other:?}"),
        }
        match reasoning_descriptor(&models[1]) {
            Some(ProviderOptionDescriptor::Select {
                current_value,
                options,
                ..
            }) => {
                assert_eq!(current_value.as_deref(), Some("medium"));
                assert_eq!(options.len(), 3);
            }
            other => panic!("unseen carbon should learn thinking: {other:?}"),
        }
    }

    #[test]
    fn blank_agent_version_is_treated_as_absent() {
        let accounts = AntigravityAccounts::default();
        let profile = Path::new("/tmp/antigravity-blank-ver");
        let setup = SessionSetup::default();
        accounts.session_started(profile, &setup, false, Some("   "));
        let Some(ObservedAccount::SignedIn { version, .. }) = accounts.observed(profile) else {
            panic!("expected SignedIn");
        };
        assert_eq!(version, None);
    }

    #[test]
    fn video_input_capabilities_survive_catalog_and_live_config_refreshes() {
        let accounts = AntigravityAccounts::default();
        let profile = Path::new("/antigravity-video-caps");
        let model_opt = json!({
            "id": "model",
            "type": "select",
            "currentValue": "gemini-4-neon",
            "options": [
                {"value": "gemini-4-neon", "name": "Gemini 4 Neon"},
                {"value": "claude-sonnet", "name": "Claude Sonnet"},
            ]
        });
        let setup = SessionSetup {
            config_options: vec![model_opt.clone()],
            ..SessionSetup::default()
        };
        accounts.session_started_with_capabilities(
            profile,
            &setup,
            false,
            Some("1.6.0"),
            true,
            true,
        );
        let assert_video_caps = |label: &str| {
            let Some(ObservedAccount::SignedIn { models, .. }) = accounts.observed(profile) else {
                panic!("{label}: expected SignedIn");
            };
            let gemini = models.iter().find(|m| m.slug == "gemini-4-neon").unwrap();
            let claude = models.iter().find(|m| m.slug == "claude-sonnet").unwrap();
            let video = gemini
                .capabilities
                .as_ref()
                .and_then(|c| c.video_input.as_ref())
                .unwrap_or_else(|| panic!("{label}: gemini must keep video_input"));
            assert_eq!(
                video.max_bytes,
                super::super::antigravity_prompt::ANTIGRAVITY_MAX_VIDEO_ATTACHMENT_BYTES
            );
            assert_eq!(
                video.max_total_bytes,
                super::super::antigravity_prompt::ANTIGRAVITY_MAX_TOTAL_INLINE_MEDIA_BYTES
            );
            assert!(video.mime_types.contains(&"video/mp4".to_owned()));
            assert!(video.mime_types.contains(&"video/quicktime".to_owned()));
            assert!(
                claude
                    .capabilities
                    .as_ref()
                    .and_then(|c| c.video_input.as_ref())
                    .is_none(),
                "{label}: claude must not advertise video_input"
            );
        };
        assert_video_caps("after session_started_with_capabilities");
        accounts.observe_catalog_thinking(profile, std::slice::from_ref(&model_opt));
        assert_video_caps("after observe_catalog_thinking");
        accounts.config_options_updated(profile, std::slice::from_ref(&model_opt));
        assert_video_caps("after config_options_updated");

        // Runtime without embeddedContext must advertise None honestly.
        let profile_no_embed = Path::new("/antigravity-no-embed");
        accounts.session_started_with_capabilities(
            profile_no_embed,
            &setup,
            false,
            Some("1.6.0"),
            true,
            false,
        );
        let Some(ObservedAccount::SignedIn { models, .. }) = accounts.observed(profile_no_embed)
        else {
            panic!("expected SignedIn");
        };
        assert!(models.iter().all(|m| {
            m.capabilities
                .as_ref()
                .and_then(|c| c.video_input.as_ref())
                .is_none()
        }));
    }

    #[test]
    fn account_generation_bumps_on_account_switch_logout_and_external_email_change() {
        use super::super::antigravity_auth::{
            AntigravityAuthConfig, AntigravityCredentialStorage, AntigravityLoginStatus,
        };
        let accounts = AntigravityAccounts::default();
        let profile = Path::new("/p-gen");
        let g0 = accounts.account_generation(profile);

        // First observation of email records identity without clearing models.
        let setup = SessionSetup {
            config_options: vec![model_select("m1", &[("m1", "Model 1")])],
            ..SessionSetup::default()
        };
        accounts.session_started(profile, &setup, false, Some("1.5.28"));
        assert!(!accounts.observe_cli_login_status(
            profile,
            AntigravityLoginStatus {
                email: Some("old@example.com".into()),
                plan: Some("Google AI Pro".into()),
            },
        ));
        assert_eq!(accounts.account_generation(profile), g0);
        match accounts.observed(profile) {
            Some(ObservedAccount::SignedIn { email, plan, .. }) => {
                assert_eq!(email.as_deref(), Some("old@example.com"));
                assert_eq!(plan.as_deref(), Some("Google AI Pro"));
            }
            other => panic!("expected signed in, got {other:?}"),
        }

        // Switching to a different email externally bumps generation and forgets stale models.
        assert!(accounts.observe_cli_login_status(
            profile,
            AntigravityLoginStatus {
                email: Some("new@example.com".into()),
                plan: None,
            },
        ));
        let g1 = accounts.account_generation(profile);
        assert!(g1 > g0);
        assert_eq!(accounts.observed(profile), None);

        // Next session inherits the newly observed email.
        accounts.session_started(profile, &setup, false, Some("1.5.28"));
        match accounts.observed(profile) {
            Some(ObservedAccount::SignedIn { email, .. }) => {
                assert_eq!(email.as_deref(), Some("new@example.com"));
            }
            other => panic!("expected signed in with new email, got {other:?}"),
        }

        // Auth storage toggle bumps generation too.
        accounts.sync_auth_config(profile, &AntigravityAuthConfig::default());
        let g2 = accounts.account_generation(profile);
        accounts.sync_auth_config(
            profile,
            &AntigravityAuthConfig {
                credential_storage: AntigravityCredentialStorage::SystemCli,
                ..Default::default()
            },
        );
        assert!(accounts.account_generation(profile) > g2);
    }
}
