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
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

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
    skills: Vec<goat2_contracts::ServerProviderSkill>,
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
    media: PromptMedia,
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

/// Locks one of the account maps. Nothing in their critical sections can panic between two fields
/// that belong together (an identity change and its generation, a check and its holder), so a
/// panic elsewhere does not end the account's probes and sessions for the host's life.
fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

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
        let mut runs = locked(&self.runs);
        runs.retain(|path, lock| path == profile || Arc::strong_count(lock) > 1);
        Arc::clone(runs.entry(profile.to_path_buf()).or_default())
    }

    /// Whether `claim` holds the profile's running check.
    fn holds(&self, profile: &Path, claim: CatalogClaim) -> bool {
        let profiles = locked(&self.profiles);
        profiles
            .get(profile)
            .is_some_and(|p| p.catalog == CatalogCheck::Running && p.owner == claim.0)
    }

    /// `f` on the profile, or None when it is new and every kept profile runs a check.
    fn with<T>(&self, profile: &Path, f: impl FnOnce(&mut Profile) -> T) -> Option<T> {
        let mut profiles = locked(&self.profiles);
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
        *locked(&self.changed) = Some(changed);
    }

    pub fn notify(&self, instance_id: &str) {
        let changed = locked(&self.changed).clone();
        if let Some(changed) = changed {
            changed(instance_id);
        }
    }

    pub fn set_commands(&self, profile: &Path, instance: &str, commands: &[serde_json::Value]) {
        let (commands, skills) =
            crate::probe::registry::normalize_registry_commands(commands).to_wire();
        self.with(profile, |p| {
            p.slash_commands = commands;
            p.skills = skills;
        });
        self.notify(instance);
    }

    pub fn commands(&self, profile: &Path) -> Vec<goat2_contracts::ServerProviderSlashCommand> {
        locked(&self.profiles)
            .get(profile)
            .map(|p| p.slash_commands.clone())
            .unwrap_or_default()
    }

    /// The commands of the same list that are skills.
    pub fn skills(&self, profile: &Path) -> Vec<goat2_contracts::ServerProviderSkill> {
        locked(&self.profiles)
            .get(profile)
            .map(|p| p.skills.clone())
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
        locked(&self.profiles)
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
            PromptMedia::default(),
        );
    }

    /// [Self::session_started_with_logout] also recording the negotiated media capabilities.
    pub fn session_started_with_capabilities(
        &self,
        profile: &Path,
        setup: &SessionSetup,
        resumed: bool,
        agent_version: Option<&str>,
        can_logout: bool,
        media: impl Into<PromptMedia>,
    ) {
        let media = media.into();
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
            p.media = media;
            let models = build_models_with_runtime(
                &setup.config_options,
                setup.models.as_ref(),
                &p.thinking,
                p.default_model.as_deref(),
                authoritative,
                effective_version.as_deref(),
                p.media,
            );
            // A new session proves its commands again. The engine replays early advertisements
            // after this point, so a provider/version change cannot inherit stale capabilities.
            p.slash_commands.clear();
            p.skills.clear();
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
                p.media,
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
            let has_model_select = options.iter().any(|o| {
                (o.get("id").and_then(Value::as_str) == Some("model")
                    || o.get("category").and_then(Value::as_str) == Some("model"))
                    && o.get("type").and_then(Value::as_str) == Some("select")
            });
            if !has_model_select {
                return;
            }
            let next = build_models_with_runtime(
                options,
                None,
                &p.thinking,
                p.default_model.as_deref(),
                false,
                observed_version.as_deref(),
                p.media,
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
        locked(&self.profiles)
            .get(profile)
            .map_or(0, |p| p.account_generation)
    }

    /// The profiles of every account this factory has seen.
    pub(super) fn known_profiles(&self) -> Vec<PathBuf> {
        locked(&self.profiles).keys().cloned().collect()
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
        let profiles = locked(&self.profiles);
        let p = profiles.get(profile)?;
        Some((
            p.account.clone()?,
            p.models_observed_at.clone(),
            p.catalog.clone(),
        ))
    }

    /// What sessions of this profile showed; None before any session.
    pub fn observed(&self, profile: &Path) -> Option<ObservedAccount> {
        locked(&self.profiles)
            .get(profile)
            .and_then(|p| p.account.clone())
    }

    /// Drop every cached observation, auth config, and run lock for a deleted instance's profile,
    /// waking any in-flight catalog check so it ends without reviving the deleted account's state.
    pub fn remove_profile(&self, profile: &Path) {
        locked(&self.profiles).remove(profile);
        locked(&self.runs).remove(profile);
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
    p.skills.clear();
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

#[derive(Clone, Copy, Default, Debug)]
pub struct PromptMedia {
    pub embedded_context: bool,
    pub audio: bool,
}

// Callers that only know embeddedContext cannot assert audio support.
impl From<bool> for PromptMedia {
    fn from(embedded_context: bool) -> Self {
        Self {
            embedded_context,
            audio: false,
        }
    }
}

#[path = "antigravity_account_models.rs"]
mod models;
pub use models::*;
#[cfg(test)]
#[path = "antigravity_account_media_tests.rs"]
mod media_tests;
#[cfg(test)]
#[path = "antigravity_account_tests.rs"]
mod tests;
