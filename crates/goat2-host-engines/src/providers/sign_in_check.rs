//! The check between a driver's "signed in" and a finished sign-in: an account another entry of the same provider
//! already uses is refused (docs/design/devlog/2026-12-23-multi-account-mcp-cli-remote.md, decision 5).
//!
//! The flow shows as verifying while the check runs. The check is a task of its own: no command waits for it, and it
//! outlives the caller that began it. Its locks are taken in one order (the instance's auth gate, the provider's gate,
//! the state) and none is held while a provider is asked. Between its last look at the flow and the end it stores,
//! both gates are held, so of two entries that finish together the second sees the first.

use std::panic::AssertUnwindSafe;

use futures_util::FutureExt as _;
use goat2_contracts::{ProviderAuthFailure, ProviderAuthFailureReason};
use tokio::sync::Notify;

use super::account_identity::{
    AccountExpectation, AccountMatchOutcome, SignIn, UnconfirmedReason, same_account,
};
use super::account_select::{match_instance, match_sign_in, same_provider};
use super::auth::{
    DRIVER_CALL_DEADLINE, auth_running, clean_auth, recycles_sessions_on_auth_change, signed_out,
    store_auth,
};
use super::*;

/// How long one sibling without a usable row may take to say who it is.
const SIBLING_DEADLINE: Duration = if cfg!(test) {
    Duration::from_millis(300)
} else {
    Duration::from_secs(10)
};
/// How often the account is read again when the entry's settings or sign-in moved during the check.
const READS: usize = 3;

const CHECKING_ACCOUNT: &str = "Checking which account signed in.";
const CHECK_CANCELLED: &str = "Sign-in cancelled. The account it saved stays signed in.";
const CHECK_BROKE: &str = "GOAT could not check this sign-in. Try again.";
const ALREADY_CHECKING: &str = "This sign-in is already being checked.";

/// The sign-in checks of all entries, part of [State].
#[derive(Default)]
pub(super) struct SignInChecks {
    /// Per instance, the check that runs now.
    running: HashMap<String, Running>,
    /// Per instance, the account its last checked sign-in ended on and the usage epoch that sign-in began: known
    /// before the row is, and void as soon as the epoch moves.
    accepted: HashMap<String, (u64, Account)>,
    /// Per instance, what says for certain who is signed in. Absent from the moment a sign-in opens until it is accepted
    /// or a check that began after it reads the instance.
    confirmed: HashMap<String, Confirmed>,
    /// Per instance, who was signed in when that was last certain. Confirms nobody, but can cast doubt on another entry.
    last_read: HashMap<String, ServerProviderAuth>,
    /// Per instance, the newest check that had begun when its last sign-in was open or ended.
    flow_checks: HashMap<String, u64>,
    /// Per instance, how often a sign-in opened, moved on or ended.
    moves: HashMap<String, u64>,
    /// Per instance, the sibling a refused sign-in was compared with, when the host had to ask who that is.
    refused: HashMap<String, Refused>,
    /// Per provider, held while one check compares and ends.
    gates: HashMap<String, Arc<tokio::sync::Mutex<()>>>,
}

/// Where the certainty comes from.
enum Confirmed {
    /// The row a check left.
    Row,
    /// [SignInChecks::accepted].
    SignIn,
}

/// What a sibling without a usable row said during the check that refused a sign-in.
struct Refused {
    flow_id: Option<String>,
    sibling: String,
    /// The sibling's usage epoch then.
    epoch: u64,
    account: Account,
}

struct Running {
    flow_id: Option<String>,
    /// The end is decided and being carried out: too late to cancel.
    deciding: bool,
    stop: Arc<Notify>,
    /// Closed when the check is over.
    ended: watch::Receiver<()>,
}

/// How a driver's sign-in state was recorded.
pub(super) struct Recorded {
    pub(super) stored: bool,
    /// The state to show instead: this flow is being checked.
    pub(super) checking: Option<ProviderAuthState>,
}

/// An account as one check of an entry read it.
struct Account {
    auth: ServerProviderAuth,
    /// The provider's id of the account, which Codex sends with its limits.
    account_id: Option<String>,
}

impl Account {
    fn sign_in(&self) -> SignIn<'_> {
        SignIn {
            auth: &self.auth,
            account_id: self.account_id.as_deref(),
        }
    }
}

async fn read_account(
    factory: &dyn EngineFactory,
    target: &ProviderTarget,
    options: &ProbeOptions,
) -> Account {
    let (probe, usage) = refresh::probe(factory, target, options).await;
    Account {
        auth: sanitize_probe(probe).auth,
        account_id: match usage {
            ProbeUsageUpdate::Snapshot(usage) => usage.account_id,
            ProbeUsageUpdate::Unchanged | ProbeUsageUpdate::Clear => None,
        },
    }
}

/// Who is signed in where, as read without any gate held.
struct Reading {
    epoch: u64,
    account: Account,
    siblings: HashMap<String, (u64, Account)>,
    /// The usage epoch of every sibling when the host looked for the ones to ask.
    sibling_epochs: HashMap<String, u64>,
    /// [SignInChecks::moves] then.
    moves: HashMap<String, u64>,
}

fn is_open(state: &State, instance_id: &str, flow_id: Option<&str>) -> bool {
    state
        .auth
        .get(instance_id)
        .is_some_and(|a| a.flow_id.as_deref() == flow_id && auth_running(&a.phase))
}

fn epoch_of(state: &State, instance_id: &str) -> u64 {
    state.usage_epochs.get(instance_id).copied().unwrap_or(0)
}

/// The account of a sibling, None while the host does not know it. A row that says signed in or signed out decides,
/// except for a signed-in account that only its id tells apart and whose id did not arrive yet.
fn known_account<'a>(state: &'a State, sibling: &ProviderInstance) -> Option<SignIn<'a>> {
    let id = sibling.instance_id.as_str();
    if let Some(row) = state.probes.get(id)
        && row.auth.status != ServerProviderAuthStatus::Unknown
    {
        let account_id = usage::reported_account_id(state, id);
        let id_missing = usage_account::needs_account_id(&sibling.driver)
            && row.auth.status == ServerProviderAuthStatus::Authenticated
            && row.auth.email.is_some()
            && row.auth.endpoint.is_none()
            && row.auth.workspace_id.is_none()
            && account_id.is_none();
        if !id_missing {
            return Some(SignIn {
                auth: &row.auth,
                account_id,
            });
        }
    }
    let (epoch, account) = state.sign_in_checks.accepted.get(id)?;
    (*epoch == epoch_of(state, id)).then(|| account.sign_in())
}

/// A finished check of the row says something else than the last sign-in: signed out, or another account. That sign-in
/// must not come back when a later check fails.
pub(super) fn forget_if_contradicted(
    state: &mut State,
    instance_id: &str,
    now: &ServerProviderAuth,
) {
    let accepted = &mut state.sign_in_checks.accepted;
    let same = accepted
        .get(instance_id)
        .is_none_or(|(_, then)| match now.status {
            ServerProviderAuthStatus::Unknown => true,
            ServerProviderAuthStatus::Unauthenticated => false,
            // Without an address the organization or plan is all that tells two accounts apart.
            ServerProviderAuthStatus::Authenticated => {
                let then = &then.auth;
                now.email == then.email
                    && (now.email.is_some()
                        || (&now.label, &now.plan_tier) == (&then.label, &then.plan_tier))
            }
        });
    if !same {
        accepted.remove(instance_id);
    }
}

/// Who signed in to the instance last, while nothing about it changed since.
pub(super) fn accepted_auth<'a>(
    state: &'a State,
    instance_id: &str,
) -> Option<&'a ServerProviderAuth> {
    let (epoch, account) = state.sign_in_checks.accepted.get(instance_id)?;
    (*epoch == epoch_of(state, instance_id)).then_some(&account.auth)
}

fn has_open_flow(state: &State, instance_id: &str) -> bool {
    let flow = state.auth.get(instance_id);
    flow.is_some_and(|flow| auth_running(&flow.phase))
}

/// Whether a sign-in of the instance is open or being checked. The driver can have saved the new account already.
pub(super) fn is_signing_in(state: &State, instance_id: &str) -> bool {
    state.sign_in_checks.running.contains_key(instance_id) || has_open_flow(state, instance_id)
}

/// A sign-in of the instance is open or just ended: who was signed in before it may be over. That goes for checks that had
/// begun by then and for what a refused sibling found out about this instance too.
pub(super) fn sign_in_moved(state: &mut State, instance_id: &str) {
    let begun = state.gens.get(instance_id).copied().unwrap_or(0);
    let checks = &mut state.sign_in_checks;
    checks.confirmed.remove(instance_id);
    checks.flow_checks.insert(instance_id.to_owned(), begun);
    *checks.moves.entry(instance_id.to_owned()).or_default() += 1;
    checks
        .refused
        .retain(|_, refused| refused.sibling != instance_id);
}

/// The instance signed out, so its last account is nobody's concern any more.
pub(super) fn forget_last_sign_in(state: &mut State, instance_id: &str) {
    state.sign_in_checks.last_read.remove(instance_id);
}

/// Whether the check that lands now began after the instance's last sign-in was over. It is the newest one, or it lands
/// over a row without a result and began after that row was made.
fn began_after_sign_in(state: &State, instance_id: &str) -> bool {
    let Some(flow) = state.sign_in_checks.flow_checks.get(instance_id) else {
        return true;
    };
    let of = |gens: &HashMap<String, u64>| gens.get(instance_id).copied().unwrap_or(0);
    let has_result = state
        .probes
        .get(instance_id)
        .is_some_and(|row| row.auth.status != ServerProviderAuthStatus::Unknown);
    of(&state.gens) > *flow && (has_result || of(&state.row_gens) >= *flow)
}

/// A check read who the instance is signed in as. The account id it read comes after this.
pub(super) fn note_check(state: &mut State, instance_id: &str, auth: &ServerProviderAuth) {
    if auth.status == ServerProviderAuthStatus::Unknown {
        return;
    }
    state.health.forget_checked_id(instance_id);
    if has_open_flow(state, instance_id) || !began_after_sign_in(state, instance_id) {
        state.sign_in_checks.confirmed.remove(instance_id);
        return;
    }
    confirm(state, instance_id, Confirmed::Row, auth);
}

fn confirm(state: &mut State, instance_id: &str, by: Confirmed, auth: &ServerProviderAuth) {
    let checks = &mut state.sign_in_checks;
    checks.confirmed.insert(instance_id.to_owned(), by);
    checks
        .last_read
        .insert(instance_id.to_owned(), auth.clone());
}

/// Who was signed in to the instance when that was last certain.
pub(super) fn last_sign_in<'a>(state: &'a State, instance_id: &str) -> Option<SignIn<'a>> {
    let auth = state.sign_in_checks.last_read.get(instance_id)?;
    Some(SignIn {
        auth,
        account_id: None,
    })
}

/// The account the instance is certainly signed in to: from its last check, or from its last sign-in while no check
/// has read it since. A session can repeat the account id of before, so only the id a check read counts.
pub(super) fn confirmed_sign_in<'a>(
    state: &'a State,
    instance_id: &str,
) -> Result<SignIn<'a>, UnconfirmedReason> {
    if is_signing_in(state, instance_id) {
        return Err(UnconfirmedReason::SigningIn);
    }
    let sign_in = match state.sign_in_checks.confirmed.get(instance_id) {
        Some(Confirmed::Row) => state.probes.get(instance_id).map(|row| SignIn {
            auth: &row.auth,
            account_id: state.health.checked_id(instance_id),
        }),
        Some(Confirmed::SignIn) => state
            .sign_in_checks
            .accepted
            .get(instance_id)
            .filter(|(epoch, _)| *epoch == epoch_of(state, instance_id))
            .map(|(_, account)| account.sign_in()),
        None => None,
    };
    sign_in
        .filter(|sign_in| sign_in.auth.status != ServerProviderAuthStatus::Unknown)
        .ok_or(UnconfirmedReason::NotChecked)
}

fn siblings<'a>(
    state: &'a State,
    own: &'a ProviderInstance,
) -> impl Iterator<Item = &'a ProviderInstance> {
    state
        .instances
        .iter()
        .filter(move |other| other.instance_id != own.instance_id && same_provider(own, other))
}

/// The sibling of own that uses account. What a sibling said when asked counts only while nothing about it moved
/// and it is not being checked itself: that check compares with this one.
fn duplicate_of<'a>(
    state: &'a State,
    own: &'a ProviderInstance,
    account: &Account,
    asked: &HashMap<String, (u64, Account)>,
) -> Option<&'a ProviderInstance> {
    siblings(state, own).find(|sibling| {
        let id = sibling.instance_id.as_str();
        let theirs = known_account(state, sibling).or_else(|| {
            let (epoch, asked) = asked.get(id)?;
            let stands =
                *epoch == epoch_of(state, id) && !state.sign_in_checks.running.contains_key(id);
            stands.then(|| asked.sign_in())
        });
        theirs.is_some_and(|theirs| same_account(&own.driver, account.sign_in(), theirs))
    })
}

/// Whether a sibling nobody can name now may have signed in since the reading. The default entry does so without a check
/// of its own; one that is being checked compares with this one.
fn sibling_moved(state: &State, own: &ProviderInstance, reading: &Reading) -> bool {
    let account = reading.account.sign_in();
    same_account(&own.driver, account, account)
        && siblings(state, own).any(|sibling| {
            let id = sibling.instance_id.as_str();
            known_account(state, sibling).is_none()
                && !state.sign_in_checks.running.contains_key(id)
                && reading.sibling_epochs.get(id) != Some(&epoch_of(state, id))
        })
}

fn ended_state(
    succeeded: &ProviderAuthState,
    phase: ProviderAuthPhase,
    message: &str,
) -> ProviderAuthState {
    ProviderAuthState {
        phase,
        authorization_url: None,
        expires_at: None,
        interaction: Some(None),
        message: Some(message.to_owned()),
        ..succeeded.clone()
    }
}

impl Providers {
    pub(super) fn locked(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Record a state the driver reported for a flow. A success that could be a second entry of one account begins the
    /// check instead, once per flow, and shows as verifying. The provider's default entry is exempt. Nothing a driver
    /// still sends for a flow that is being checked is recorded.
    pub(super) fn settle_sign_in(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
        state: ProviderAuthState,
        keep: impl FnOnce(Option<&ProviderAuthState>) -> bool,
    ) -> Result<Recorded, ProviderRefusal> {
        if let Some(checking) = self
            .checked_flow(instance_id)
            .filter(|open| open.flow_id == state.flow_id)
        {
            return Ok(Recorded {
                stored: false,
                checking: Some(checking),
            });
        }
        let own = (state.phase == ProviderAuthPhase::Succeeded
            && state.instance_id.as_str() == instance_id)
            .then(|| self.instance(instance_id))
            .flatten()
            .filter(|own| own.instance_id != own.driver)
            .filter(|own| siblings(&self.locked(), own).next().is_some());
        let Some(own) = own else {
            return Ok(Recorded {
                stored: self.record_auth_if(host, instance_id, state, keep)?,
                checking: None,
            });
        };
        let succeeded = clean_auth(instance_id, state);
        let verifying = ended_state(&succeeded, ProviderAuthPhase::Verifying, CHECKING_ACCOUNT);
        let stop = Arc::new(Notify::new());
        let (over, ended) = watch::channel(());
        {
            let mut s = self.locked();
            let current = s.auth.get(instance_id);
            let begun = s.sign_in_checks.running.get(instance_id);
            if begun.is_some_and(|check| check.flow_id == succeeded.flow_id) {
                return Ok(Recorded {
                    stored: false,
                    checking: Some(current.cloned().unwrap_or(verifying)),
                });
            }
            if !keep(current) {
                return Ok(Recorded {
                    stored: false,
                    checking: None,
                });
            }
            s.auth.insert(instance_id.to_owned(), verifying.clone());
            sign_in_moved(&mut s, instance_id);
            s.sign_in_checks.running.insert(
                instance_id.to_owned(),
                Running {
                    flow_id: succeeded.flow_id.clone(),
                    deciding: false,
                    stop: Arc::clone(&stop),
                    ended,
                },
            );
        }
        self.publish(host);
        let owned = host.clone_host();
        let task = tokio::spawn(async move {
            let providers = owned.providers();
            providers.run_check(&*owned, &own, &succeeded, &stop).await;
            drop(over);
        });
        host.track(&task);
        Ok(Recorded {
            stored: true,
            checking: Some(verifying),
        })
    }

    /// What to answer for a success that was not stored: how the same flow already ended, when it did.
    pub(super) fn end_shown(
        &self,
        instance_id: &str,
        reported: ProviderAuthState,
    ) -> ProviderAuthState {
        self.locked()
            .auth
            .get(instance_id)
            .filter(|shown| {
                reported.phase == ProviderAuthPhase::Succeeded && shown.flow_id == reported.flow_id
            })
            .cloned()
            .unwrap_or(reported)
    }

    /// Whether the ended sign-in leaves the person with the expected account. One refused as a duplicate does so only
    /// when the entry it names is confirmed as that account; the refused entry itself stays without it.
    pub fn sign_in_outcome(
        &self,
        expected: &AccountExpectation,
        ended: &ProviderAuthState,
    ) -> AccountMatchOutcome {
        let state = self.locked();
        let own = ended.instance_id.as_str();
        let duplicate = ended.failure.as_ref().filter(|failure| {
            ended.phase == ProviderAuthPhase::Failed
                && failure.reason == ProviderAuthFailureReason::DuplicateAccount
        });
        let id = duplicate.map_or(own, |failure| failure.instance_id.as_str());
        let unconfirmed = |reason| AccountMatchOutcome::IdentityUnconfirmed {
            instance_id: id.to_owned(),
            reason,
        };
        if duplicate.is_none() && ended.phase != ProviderAuthPhase::Succeeded {
            return unconfirmed(if auth_running(&ended.phase) {
                UnconfirmedReason::SigningIn
            } else {
                UnconfirmedReason::NotSignedIn
            });
        }
        let Some(instance) = state.instances.iter().find(|i| i.instance_id == id) else {
            return unconfirmed(UnconfirmedReason::NotSignedIn);
        };
        let mut outcome = match_instance(&state, instance, expected);
        if duplicate.is_none() {
            return outcome;
        }
        if outcome == unconfirmed(UnconfirmedReason::NotChecked)
            && let Some(refused) = state.sign_in_checks.refused.get(own)
            && refused.flow_id == ended.flow_id
            && refused.sibling == id
            && refused.epoch == epoch_of(&state, id)
        {
            outcome = match_sign_in(&state, instance, expected, refused.account.sign_in());
        }
        match outcome {
            AccountMatchOutcome::Matched { instance_id } => {
                AccountMatchOutcome::AlreadySatisfied { instance_id }
            }
            other => other,
        }
    }

    /// The state of the flow being checked for the instance, while it is still open.
    pub(super) fn checked_flow(&self, instance_id: &str) -> Option<ProviderAuthState> {
        let state = self.locked();
        let check = state.sign_in_checks.running.get(instance_id)?;
        is_open(&state, instance_id, check.flow_id.as_deref())
            .then(|| state.auth.get(instance_id).cloned())
            .flatten()
    }

    /// Refuses an answer for a flow the provider already accepted.
    pub(super) fn refuse_answer_during_check(
        &self,
        instance_id: &str,
        flow_id: &str,
    ) -> Result<(), ProviderRefusal> {
        match self.checked_flow(instance_id) {
            Some(open) if open.flow_id.as_deref() == Some(flow_id) => {
                Err(ProviderRefusal::Invalid(ALREADY_CHECKING.into()))
            }
            _ => Ok(()),
        }
    }

    /// Waits until the instance has no check, or only one of another flow than the one named.
    pub(super) async fn check_over(&self, instance_id: &str, flow_id: Option<&str>) {
        let ended = {
            let state = self.locked();
            state
                .sign_in_checks
                .running
                .get(instance_id)
                .filter(|check| check.flow_id.as_deref() == flow_id)
                .map(|check| check.ended.clone())
        };
        if let Some(mut ended) = ended {
            while ended.changed().await.is_ok() {}
        }
    }

    /// Before a new sign-in: a check whose flow is over (cancelled, signed out) stops, and is gone when this returns.
    pub(super) async fn clear_old_check(&self, instance_id: &str) -> Result<(), ProviderRefusal> {
        let old = {
            let state = self.locked();
            let check = state.sign_in_checks.running.get(instance_id);
            check.map(|check| {
                check.stop.notify_one();
                check.flow_id.clone()
            })
        };
        let Some(flow_id) = old else {
            return Ok(());
        };
        tokio::time::timeout(
            DRIVER_CALL_DEADLINE,
            self.check_over(instance_id, flow_id.as_deref()),
        )
        .await
        .map_err(|_| {
            ProviderRefusal::Internal(
                "The previous sign-in is still ending. Try again in a moment.".into(),
            )
        })
    }

    /// Cancel a flow that is being checked. The driver is not asked: for it the flow is over, and the account is saved.
    /// None when the flow is not being checked. A check that already carries its end out is not stopped.
    pub(super) fn cancel_check(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
        flow_id: &str,
    ) -> Option<ProviderAuthState> {
        let cancelled = {
            let mut guard = self.locked();
            let s = &mut *guard;
            let check = s
                .sign_in_checks
                .running
                .get(instance_id)
                .filter(|check| check.flow_id.as_deref() == Some(flow_id))?;
            let current = s
                .auth
                .get(instance_id)
                .filter(|a| a.flow_id.as_deref() == Some(flow_id))?
                .clone();
            if check.deciding || !auth_running(&current.phase) {
                return Some(current);
            }
            check.stop.notify_one();
            let cancelled = ended_state(&current, ProviderAuthPhase::Cancelled, CHECK_CANCELLED);
            // The saved account may be another one than the row's.
            invalidate_probes(s, instance_id);
            s.auth.insert(instance_id.to_owned(), cancelled.clone());
            cancelled
        };
        self.publish(host);
        self.reprobe_after_sign_in(host, instance_id);
        Some(cancelled)
    }

    async fn run_check(
        &self,
        host: &dyn ProvidersHost,
        own: &ProviderInstance,
        succeeded: &ProviderAuthState,
        stop: &Arc<Notify>,
    ) {
        let id = own.instance_id.as_str();
        let flow_id = succeeded.flow_id.as_deref();
        // The flow's session barrier is the check's from here to its end. Taken outside the part a cancel stops, since a
        // half-taken barrier would stay.
        let recycles = recycles_sessions_on_auth_change(&own.driver);
        if recycles
            && let Some(flow_id) = flow_id
            && let Err(why) = self.acquire_flow_auth_barrier(host, id, flow_id).await
        {
            tracing::warn!(
                instance = id,
                ?why,
                "sessions still run during a sign-in check"
            );
        }
        let checked = AssertUnwindSafe(self.check_account(host, id, succeeded, stop))
            .catch_unwind()
            .await;
        if checked.is_err() {
            tracing::error!(instance = id, "a sign-in check broke");
            let failed = ended_state(succeeded, ProviderAuthPhase::Failed, CHECK_BROKE);
            self.end_unconfirmed(host, id, failed, false);
        }
        if recycles && !self.release_flow_auth_barrier(host, id, flow_id).await {
            self.recycle_with_auth_barrier(host, id).await;
        }
        let mut state = self.locked();
        let running = &mut state.sign_in_checks.running;
        if running.get(id).is_some_and(|r| Arc::ptr_eq(&r.stop, stop)) {
            running.remove(id);
        }
    }

    /// Ends the open flow without a success. The account in place may be another one than before, so the row starts over,
    /// unless a sign-out just did that.
    fn end_unconfirmed(
        &self,
        host: &dyn ProvidersHost,
        id: &str,
        end: ProviderAuthState,
        signed_out: bool,
    ) {
        {
            let mut state = self.locked();
            if !is_open(&state, id, end.flow_id.as_deref()) {
                return;
            }
            if !signed_out {
                invalidate_probes(&mut state, id);
            }
            state.auth.insert(id.to_owned(), end);
        }
        self.publish(host);
        if !signed_out {
            self.reprobe_after_sign_in(host, id);
        }
    }

    async fn check_account(
        &self,
        host: &dyn ProvidersHost,
        id: &str,
        succeeded: &ProviderAuthState,
        stop: &Notify,
    ) {
        for read in 1..=READS {
            // Everything that waits before the end is decided stops with the flow.
            let ready = async {
                let reading = self.read_accounts(id, succeeded.flow_id.as_deref()).await?;
                let change = self.auth_gate(id).lock_owned().await;
                let one_at_a_time = self.provider_gate(id)?.lock_owned().await;
                Some((reading, change, one_at_a_time))
            };
            let ready = tokio::select! {
                biased;
                () = stop.notified() => None,
                ready = ready => ready,
            };
            let Some((reading, _change, _one_at_a_time)) = ready else {
                return;
            };
            if self
                .end_checked(host, id, succeeded, reading, read == READS)
                .await
            {
                return;
            }
        }
    }

    /// The gate of the instance's provider: registry agents share a driver, but each is a provider of its own.
    fn provider_gate(&self, id: &str) -> Option<Arc<tokio::sync::Mutex<()>>> {
        let own = self.instance(id)?;
        let provider = match &own.acp_agent_id {
            Some(agent) => format!("{}:{agent}", own.driver),
            None => own.driver,
        };
        let mut state = self.locked();
        Some(Arc::clone(
            state.sign_in_checks.gates.entry(provider).or_default(),
        ))
    }

    /// Asks the driver who signed in, and each sibling the host knows nothing about. Publishes nothing. None when the
    /// flow is over.
    async fn read_accounts(&self, id: &str, flow_id: Option<&str>) -> Option<Reading> {
        let (own, factory, target, epoch) = {
            // Not while a sign-out or another change of this entry runs.
            let _change = self.auth_gate(id).lock_owned().await;
            let epoch = {
                let state = self.locked();
                if !is_open(&state, id, flow_id) {
                    return None;
                }
                epoch_of(&state, id)
            };
            let (own, factory) = self.lookup(id).ok()?;
            let target = self.target_of(&own);
            (own, factory, target, epoch)
        };
        let options = ProbeOptions::default();
        let account = match target {
            Ok(target) => read_account(&*factory, &target, &options).await,
            Err(_) => Account {
                auth: unknown_auth(),
                account_id: None,
            },
        };
        let mut reading = Reading {
            epoch,
            account,
            siblings: HashMap::new(),
            sibling_epochs: HashMap::new(),
            moves: HashMap::new(),
        };
        // An account without a name, or without the id it needs, compares with nothing, itself included.
        let account = &reading.account;
        if !same_account(&own.driver, account.sign_in(), account.sign_in()) {
            return Some(reading);
        }
        let unknown: Vec<(ProviderInstance, u64)> = {
            let state = self.locked();
            if duplicate_of(&state, &own, &reading.account, &reading.siblings).is_some() {
                return Some(reading);
            }
            reading.moves.clone_from(&state.sign_in_checks.moves);
            reading.sibling_epochs = siblings(&state, &own)
                .map(|s| (s.instance_id.clone(), epoch_of(&state, &s.instance_id)))
                .collect();
            siblings(&state, &own)
                .filter(|s| known_account(&state, s).is_none())
                .filter(|s| !state.sign_in_checks.running.contains_key(&s.instance_id))
                .map(|s| (s.clone(), epoch_of(&state, &s.instance_id)))
                .collect()
        };
        let asked = unknown.into_iter().map(|(sibling, epoch)| {
            let options = &options;
            async move {
                let factory = self.factory_of(&sibling)?;
                let target = self.target_of(&sibling).ok()?;
                let asked = read_account(&*factory, &target, options);
                let account = tokio::time::timeout(SIBLING_DEADLINE, asked).await.ok()?;
                Some((sibling.instance_id, (epoch, account)))
            }
        });
        reading.siblings = futures_util::future::join_all(asked)
            .await
            .into_iter()
            .flatten()
            .collect();
        Some(reading)
    }

    /// Stores how the flow ends, with both gates held. False when the entry or a sibling changed since the reading, so
    /// who is signed in has to be read again; on the last reading that is accepted as an account nobody named.
    async fn end_checked(
        &self,
        host: &dyn ProvidersHost,
        id: &str,
        succeeded: &ProviderAuthState,
        mut reading: Reading,
        last: bool,
    ) -> bool {
        let (own, sibling) = {
            let mut guard = self.locked();
            let s = &mut *guard;
            let own = s.instances.iter().find(|i| i.instance_id == id).cloned();
            let Some(own) = own.filter(|_| is_open(s, id, succeeded.flow_id.as_deref())) else {
                return true;
            };
            let current = epoch_of(s, id) == reading.epoch;
            if !current && !last {
                return false;
            }
            let sibling = current
                .then(|| duplicate_of(s, &own, &reading.account, &reading.siblings).cloned())
                .flatten();
            if sibling.is_none() && !last && sibling_moved(s, &own, &reading) {
                return false;
            }
            match sibling {
                Some(sibling) => {
                    if let Some(check) = s.sign_in_checks.running.get_mut(id) {
                        check.deciding = true;
                    }
                    s.sign_in_checks.refused.remove(id);
                    let id_there = &sibling.instance_id;
                    let moved = s.sign_in_checks.moves.get(id_there) != reading.moves.get(id_there);
                    if let Some((epoch, account)) = reading.siblings.remove(id_there)
                        && !moved
                    {
                        let refused = Refused {
                            flow_id: succeeded.flow_id.clone(),
                            sibling: sibling.instance_id.clone(),
                            epoch,
                            account,
                        };
                        s.sign_in_checks.refused.insert(id.to_owned(), refused);
                    }
                    (own, sibling)
                }
                None => {
                    // One step: the success, the one new epoch it brings, and the account under that epoch.
                    store_auth(s, id, succeeded.clone());
                    if current {
                        confirm(s, id, Confirmed::SignIn, &reading.account.auth);
                        let account = (epoch_of(s, id), reading.account);
                        s.sign_in_checks.accepted.insert(id.to_owned(), account);
                    }
                    drop(guard);
                    self.publish(host);
                    self.reprobe_after_sign_in(host, id);
                    return true;
                }
            }
        };
        self.refuse_duplicate(host, &own, &sibling, succeeded).await;
        true
    }

    /// Ends the flow as a second entry of sibling's account, and signs own out when that cannot reach anyone else.
    async fn refuse_duplicate(
        &self,
        host: &dyn ProvidersHost,
        own: &ProviderInstance,
        sibling: &ProviderInstance,
        succeeded: &ProviderAuthState,
    ) {
        let id = own.instance_id.as_str();
        let alias = sibling
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        let name = alias.as_deref().unwrap_or(&sibling.instance_id);
        let own_credentials = self.has_own_credentials(own);
        let signed_out = own_credentials && self.sign_out_duplicate(host, own).await;
        let outcome = match (signed_out, own_credentials) {
            (true, _) => "This entry was signed out again.",
            (false, true) => "GOAT could not sign this entry out again. Sign it out yourself.",
            (false, false) => {
                "It was not signed out here, because its saved sign-in may be shared with another entry."
            }
        };
        let message = format!("This account is already signed in as {name}. {outcome}");
        let mut refused = ended_state(succeeded, ProviderAuthPhase::Failed, &message);
        refused.failure = Some(ProviderAuthFailure {
            reason: ProviderAuthFailureReason::DuplicateAccount,
            instance_id: ProviderInstanceId::new(sibling.instance_id.clone()),
            alias,
        });
        tracing::info!(
            instance = id,
            sibling = %sibling.instance_id,
            "a sign-in ended on an account another entry uses"
        );
        self.end_unconfirmed(host, id, refused, signed_out);
    }

    async fn sign_out_duplicate(&self, host: &dyn ProvidersHost, own: &ProviderInstance) -> bool {
        let Some(factory) = self.factory_of(own) else {
            return false;
        };
        let Ok(target) = self.target_of(own) else {
            return false;
        };
        // Always stops the entry's sessions: they would go on with an account that is being signed out.
        signed_out(
            &self
                .sign_out_held(host, own, &*factory, &target, true)
                .await,
        )
    }

    /// The folder that alone decides the entry's sign-in. Values a sign-in saved for the entry are its own and go with
    /// the sign-out, so they do not make the folder unknown.
    fn credential_home(&self, instance: &ProviderInstance) -> Option<PathBuf> {
        let factory = self.factory_of(instance)?;
        let mut target = self.target_of(instance).ok()?;
        if let Some(launch) = target.launch.as_mut() {
            launch
                .env
                .retain(|name, _| !instance.sign_in_environment.contains(name));
        }
        factory
            .credential_home(&target)
            .filter(|home| home.is_absolute())
    }

    /// Whether both entries certainly keep their sign-in in one folder.
    pub(super) fn shares_credentials(&self, a: &ProviderInstance, b: &ProviderInstance) -> bool {
        let home = |i| {
            self.credential_home(i)
                .and_then(|home| home.canonicalize().ok())
        };
        home(a).zip(home(b)).is_some_and(|(a, b)| {
            a == b || goat2_engine_api::private_fs::same_file_identity(&a, &b).unwrap_or(false)
        })
    }

    /// Whether signing own out provably leaves every other entry of its driver signed in: each one's folder is known and
    /// is another one.
    fn has_own_credentials(&self, own: &ProviderInstance) -> bool {
        let Some(home) = self
            .credential_home(own)
            .and_then(|home| home.canonicalize().ok())
        else {
            return false;
        };
        let others: Vec<ProviderInstance> = {
            let state = self.locked();
            let others = state.instances.iter();
            others
                .filter(|i| i.driver == own.driver && i.instance_id != own.instance_id)
                .cloned()
                .collect()
        };
        others.iter().all(|other| {
            self.credential_home(other)
                .is_some_and(|theirs| match theirs.canonicalize() {
                    Ok(theirs) => {
                        theirs != home
                            && goat2_engine_api::private_fs::same_file_identity(&theirs, &home)
                                .is_ok_and(|same| !same)
                    }
                    // A folder that does not exist yet is not this one.
                    Err(error) => error.kind() == std::io::ErrorKind::NotFound,
                })
        })
    }
}

#[cfg(test)]
#[path = "sign_in_check_tests.rs"]
mod tests;
