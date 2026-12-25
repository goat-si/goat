//! Codex sign-in for a provider instance, through Codex's own login (owner decision: GOAT 2 never
//! holds OpenAI tokens). Each flow runs a short-lived `codex app-server` in the instance's home
//! (its auth overlay, src/home_layout.rs), so a second account signs in to itself, and Codex
//! writes the instance's private `auth.json`: `account/login/start` (ChatGPT browser or device
//! code), `account/login/completed`, `account/logout`; a cancelled or expired flow ends its
//! Codex process, and Codex's login server with it.
//!
//! The flow states, phases and messages are v1's provider-auth flow
//! (packages/provider-core/src/server/providerAuthFlow.ts at goat 916b5ccc): starting ->
//! waiting (the interaction) -> verifying -> succeeded | failed, cancelled on cancel, idle after
//! logout, a 5 minute expiry. v1's own OpenAI OAuth client (CodexChatGptAuth.ts: GOAT-held
//! tokens, token sharing, saved ChatGPT profiles) is deliberately not carried.
//! The authorization URL is only in the returned states (never logged).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::task::JoinHandle;

use goat2_contracts::{
    CredentialOwner, ProviderAuthInteraction, ProviderAuthMethod, ProviderAuthMethodType,
    ProviderAuthPhase, ProviderAuthResponse, ProviderAuthState, ProviderCredentialField,
    ProviderInstanceId,
};
use goat2_engine_api::{EngineError, ProviderTarget};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, timeout_at};

use crate::engine::fence::{self, Purpose};
use crate::engine::{
    CodexEngineOptions, base_launch, instance_layout, instance_options, materialize,
};
use crate::home_layout::Redactor;
use crate::probe::format_rfc3339_ms;
use crate::process::ChildProcess;
use crate::protocol::client::InitializeParams;
use crate::protocol::methods;
use crate::protocol::server::Notification;
use crate::transport::{CallError, Connection, Inbound};

/// "Sign in with ChatGPT" (v1 method id): Codex's browser login with its own local callback.
pub const METHOD_CHATGPT: &str = "chatgpt";
/// ChatGPT sign-in with a one-time code entered on another device or browser.
pub const METHOD_DEVICE_CODE: &str = "chatgpt-device-code";
/// An OpenAI API key, which Codex saves in the instance's home (v1's credentials method shape,
/// as provider-grok's API key).
pub const METHOD_API_KEY: &str = "api-key";
/// The one secret field of the API-key interaction.
pub const API_KEY_FIELD: &str = "apiKey";
/// A Codex answer the flow waits for (initialize, login start, account read, logout).
const CALL_TIMEOUT: Duration = Duration::from_secs(30);

const STARTING: &str = "Starting sign-in.";
const WAITING: &str = "Complete sign-in to continue.";
const VERIFYING: &str = "Checking provider sign-in.";
const SUCCEEDED: &str = "Sign-in complete.";
const FAILED: &str = "Sign-in failed. Start again.";
const EXPIRED: &str = "Sign-in expired. Start again.";
const CANCELLED: &str = "Sign-in cancelled.";
const NOT_COMPLETED: &str = "ChatGPT sign-in could not be completed. Start again.";
/// Beyond the process's own kill grace, how long a canceller waits for the flow to end before
/// it is aborted (which kills its Codex).
const STOP_MARGIN: Duration = Duration::from_secs(2);
/// Proactive Codex token-refresh cadence (`#49277` / `CodexManagedTokenProtocol.ts`).
/// Setting interval 0 disables proactive refresh in Codex and can wedge turns on HTTP 400.
pub const TOKEN_REFRESH_INTERVAL: Duration = Duration::from_secs(30);
/// Renew ChatGPT OAuth tokens this far ahead of expiry to absorb cache window, helper timeout,
/// and clock skew (`#49277` / `CodexManagedTokenProtocol.ts`: 3 minutes).
pub const TOKEN_RENEWAL_MARGIN: Duration = Duration::from_secs(3 * 60);
const REFRESH_COOLDOWN: &str = "ChatGPT cannot renew this connection yet. Try again shortly.";
const REFRESH_FAILED: &str = "Could not renew the ChatGPT connection. Retry, or sign in again.";
/// Logout answers within this, so the host (30 s) always records an outcome.
const LOGOUT_TIMEOUT: Duration = Duration::from_secs(20);
const UNKNOWN_METHOD: &str = "The provider did not advertise this sign-in method.";
const IN_PROGRESS: &str = "Provider setup is already in progress.";
const STILL_ENDING: &str = "The previous sign-in is still ending. Try again in a moment.";
const NOT_ACTIVE: &str = "This sign-in is no longer active in this client.";
const SIGNED_OUT: &str = "Signed out.";
const SIGN_OUT_FAILED: &str = "Could not sign out. Try again.";
const ENTER_KEY: &str = "Enter an API key to continue.";
/// Codex never checks a key it saves (owner decision: no check here).
const KEY_SAVED: &str = "Codex saved this API key. It is checked the first time Codex uses it.";
const KEY_REFUSED: &str = "Codex did not accept this API key. Check it and try again.";
const INTERACTION_GONE: &str = "This sign-in interaction is no longer available.";
const RESPONSE_IN_PROGRESS: &str = "A sign-in response is already in progress.";
const NO_CALLBACK: &str = "This sign-in does not take a pasted address.";
const WRONG_CALLBACK: &str = "This address does not belong to the running sign-in. Copy the whole address the browser shows after you sign in.";
const CALLBACK_FAILED: &str = "Codex could not finish the sign-in with this address. Start again.";

/// The sign-in flows, one slot per provider instance (v1 keeps one flow per instance).
///
/// A slot owns its flow's update sender, so publishing is atomic with ending: once cancel,
/// logout or the flow itself has ended the flow, nothing more is sent, exactly one terminal state
/// went out (returned by the canceller, or sent by the flow), and the sender is closed. Starting,
/// cancelling and signing out an instance are serialized, and a canceller waits for the flow's
/// Codex to end, so an old login never overlaps a new one or a logout in the same home.
#[derive(Default)]
pub struct AuthFlows {
    slots: Mutex<HashMap<String, Arc<Slot>>>,
    /// Instances whose credentials Codex refused on a turn (shared with the sessions).
    pub(crate) rejected: Arc<Rejections>,
}

/// Expiry schedule used to decide when a ChatGPT OAuth session should proactively refresh
/// (`#49277` parity) before an active turn hits HTTP 400/401.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenRefreshSchedule {
    /// Epoch milliseconds when the current access token expires.
    pub expires_at_ms: i64,
    /// Optional server-supplied earliest epoch milliseconds to attempt renewal
    /// (`earliest_refresh_at`).
    pub earliest_refresh_at_ms: Option<i64>,
    /// Pre-expiry skew window before `expires_at_ms` (defaults to [TOKEN_RENEWAL_MARGIN]).
    pub renewal_margin_ms: i64,
}

impl TokenRefreshSchedule {
    pub fn new(expires_at_ms: i64) -> Self {
        Self {
            expires_at_ms,
            earliest_refresh_at_ms: None,
            renewal_margin_ms: TOKEN_RENEWAL_MARGIN.as_millis() as i64,
        }
    }

    pub fn with_earliest_refresh_at(mut self, earliest_refresh_at_ms: Option<i64>) -> Self {
        self.earliest_refresh_at_ms = earliest_refresh_at_ms;
        self
    }

    pub fn with_renewal_margin(mut self, margin: Duration) -> Self {
        self.renewal_margin_ms = margin.as_millis().min(i64::MAX as u128) as i64;
        self
    }

    pub fn is_expired(&self, now_ms: i64) -> bool {
        now_ms >= self.expires_at_ms
    }

    /// Whether a token should stay as-is, refresh proactively before expiry, or refresh mandatorily.
    pub fn decision(&self, now_ms: i64) -> RefreshDecision {
        let margin = self.renewal_margin_ms.max(0);
        if self.expires_at_ms.saturating_sub(now_ms) > margin {
            return RefreshDecision::Fresh;
        }
        if let Some(earliest) = self.earliest_refresh_at_ms
            && earliest > now_ms
        {
            return if self.expires_at_ms > now_ms {
                RefreshDecision::Fresh
            } else {
                RefreshDecision::CooldownExpired
            };
        }
        if self.expires_at_ms > now_ms {
            RefreshDecision::ProactiveRefresh
        } else {
            RefreshDecision::ExpiredRefreshRequired
        }
    }
}

/// Decision produced by [TokenRefreshSchedule::decision].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshDecision {
    /// Outside the pre-expiry skew window (or waiting for `earliest_refresh_at` while unexpired).
    Fresh,
    /// Inside the pre-expiry skew window (`expires_at - margin <= now < expires_at`): refresh now,
    /// falling back to the still-unexpired session on transient errors.
    ProactiveRefresh,
    /// Already expired (`now >= expires_at`): refresh is mandatory and failures cannot fall back.
    ExpiredRefreshRequired,
    /// Already expired while still inside `earliest_refresh_at` cooldown.
    CooldownExpired,
}

/// Whether a refresh failure is transient (safe to retry on next tick while unexpired) or permanent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshErrorKind {
    Transient,
    Permanent,
}

/// Outcome of [AuthFlows::refresh_account] / [AuthFlows::ensure_fresh_account].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefreshOutcome {
    /// Token is still outside the pre-expiry renewal window; Codex was not spawned.
    Fresh,
    /// Codex proactively refreshed the ChatGPT credentials in the instance home.
    Refreshed { email: Option<String> },
    /// Refresh failed transiently while the existing token is still unexpired; retry next tick.
    StillValidAfterTransientError { reason: String },
    /// Instance is authenticated with a non-ChatGPT account (e.g. API key).
    NotChatGpt,
}

/// Classifies an OAuth/RPC refresh error into transient vs permanent (`#49277` parity:
/// HTTP 400/401/403 and `invalid_grant`/`invalid_client` are always permanent;
/// HTTP 408/429/5xx, `temporarily_unavailable`, `server_error`, or timeout are transient).
pub fn classify_refresh_error(code: Option<i64>, message: &str) -> RefreshErrorKind {
    if matches!(code, Some(400 | 401 | 403)) {
        return RefreshErrorKind::Permanent;
    }
    let lower = message.to_ascii_lowercase();
    if lower.contains("invalid_grant") || lower.contains("invalid_client") {
        return RefreshErrorKind::Permanent;
    }
    if matches!(code, Some(408 | 429) | Some(500..=599)) {
        return RefreshErrorKind::Transient;
    }
    const TRANSIENT_MARKERS: [&str; 16] = [
        "temporarily_unavailable",
        "server_error",
        "timeout",
        "timed out",
        "connection reset",
        "connection refused",
        "rate limit",
        "too many requests",
        "http 408",
        "http 429",
        "http 500",
        "http 502",
        "http 503",
        "http 504",
        "502 bad gateway",
        "503 service unavailable",
    ];
    if TRANSIENT_MARKERS.iter().any(|m| lower.contains(m)) {
        RefreshErrorKind::Transient
    } else {
        RefreshErrorKind::Permanent
    }
}

/// Instances whose saved credentials Codex refused on a turn (owner decision: a wrong API key
/// must not stay silent). The instance probe reports the key rejected until a sign-in
/// completes, the instance signs out, or a newer turn completes. Kept in memory: after a host
/// restart the next refused turn marks it again.
///
/// GOAT cannot see which credentials a Codex turn used, so a turn counts only when it lies
/// wholly outside every credential change. A sign-in or sign-out opens a change window just
/// before its Codex can write credentials (before `account/login/start` or
/// `account/logout`) and closes it once that Codex has ended. A turn takes a ticket just
/// before turn/start is written; its result is ignored when a window is open as it ends, or
/// closed after it started. Among turns that count, the one that started last wins, so an
/// older turn finishing late cannot undo what a newer one reported.
#[derive(Default)]
pub struct Rejections {
    next: std::sync::atomic::AtomicU64,
    state: Mutex<HashMap<String, RejectionState>>,
}

#[derive(Default, Clone, Copy)]
struct RejectionState {
    rejected: bool,
    /// Ticket of the last turn result applied.
    last: u64,
    /// Credential changes open now.
    changing: u32,
    /// Ticket taken when the last credential change closed.
    changed_at: u64,
}

impl Rejections {
    /// Stable across turn tickets. Never reuse a catalog during a credential change.
    pub(crate) fn credential_ticket(&self, instance: &str) -> Option<u64> {
        let state = lock(&self.state);
        let entry = state.get(instance).copied().unwrap_or_default();
        (entry.changing == 0).then_some(entry.changed_at)
    }

    /// A ticket for a turn about to use the instance's current credentials.
    pub fn ticket(&self) -> u64 {
        self.next
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            .saturating_add(1)
    }

    /// A turn holding `ticket` ended: Codex refused the credentials, or the turn ran.
    /// Ignored (returns false) when the turn overlapped a credential change or a newer turn's
    /// result is already applied.
    pub fn report(&self, instance: &str, ticket: u64, rejected: bool) -> bool {
        let mut state = lock(&self.state);
        let entry = state.entry(instance.to_string()).or_default();
        if entry.changing > 0 || ticket < entry.changed_at || ticket <= entry.last {
            return false;
        }
        entry.rejected = rejected;
        entry.last = ticket;
        true
    }

    /// Open a credential change on `instance`: call it just before Codex may write the
    /// instance's credentials. Dropping the change without [CredentialChange::finish] closes it
    /// as "credentials may have changed, sign-in not confirmed" (the mark is kept).
    pub fn begin_change(self: &Arc<Self>, instance: &str) -> CredentialChange {
        lock(&self.state)
            .entry(instance.to_string())
            .or_default()
            .changing += 1;
        CredentialChange {
            rejections: Arc::clone(self),
            instance: instance.to_string(),
            open: true,
            group: None,
            confirmed_since: None,
        }
    }

    pub fn contains(&self, instance: &str) -> bool {
        lock(&self.state).get(instance).is_some_and(|s| s.rejected)
    }
}

/// An open credential change (see [Rejections]); close it once the Codex that may write the
/// credentials has ended.
pub struct CredentialChange {
    rejections: Arc<Rejections>,
    instance: String,
    open: bool,
    /// Process group of the Codex that may write the credentials: the change closes only once
    /// it is gone, also when the flow is aborted or its future dropped (review: a killed Codex
    /// may still be running when its handle is dropped).
    group: Option<u32>,
    /// A check that began at this ticket confirmed the sign-in (see [Self::finish_confirmed_since]).
    confirmed_since: Option<u64>,
}

impl CredentialChange {
    /// The Codex that may write the credentials runs as process group `pgid`.
    pub fn watch(&mut self, pgid: u32) {
        self.group = Some(pgid);
    }

    /// Close the change; `confirmed` = the sign-in succeeded or the instance signed out, so an
    /// earlier refusal no longer applies.
    pub fn finish(mut self, confirmed: bool) {
        self.close(confirmed);
    }

    /// Close the change after a check that began at `since` (a [Rejections::ticket] taken before
    /// the change opened) confirmed the sign-in works: an earlier refusal is cleared only if
    /// nothing newer happened, decided at the close under the lock: no other change open, none
    /// closed since `since`, and no turn result counted since `since`.
    pub fn finish_confirmed_since(mut self, since: u64) {
        self.confirmed_since = Some(since);
        self.close(false);
    }

    fn close(&mut self, confirmed: bool) {
        if !std::mem::take(&mut self.open) {
            return;
        }
        let rejections = Arc::clone(&self.rejections);
        let instance = std::mem::take(&mut self.instance);
        let since = self.confirmed_since;
        let Some(pgid) = self.group.filter(|g| crate::process::group_exists(*g)) else {
            return close_change(&rejections, &instance, confirmed, since);
        };
        // Its Codex may still be writing: close once the group is gone. A group that outlives
        // the wait (or no runtime to wait on) leaves the change open, so no turn counts and the
        // rejected state stays as it is: fail closed.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let until = tokio::time::Instant::now() + GROUP_GONE_WAIT;
                while tokio::time::Instant::now() < until {
                    if !crate::process::group_exists(pgid) {
                        return close_change(&rejections, &instance, confirmed, since);
                    }
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
            });
        }
    }
}

/// How long a credential change (and a slot after an abort) waits for a killed Codex's group.
const GROUP_GONE_WAIT: Duration = Duration::from_secs(10);

fn close_change(rejections: &Rejections, instance: &str, confirmed: bool, since: Option<u64>) {
    let mut state = lock(&rejections.state);
    let entry = state.entry(instance.to_string()).or_default();
    entry.changing = entry.changing.saturating_sub(1);
    // CredentialChange::finish_confirmed_since: nothing newer than the check that confirmed.
    let unchanged_since =
        since.is_some_and(|s| entry.changing == 0 && entry.changed_at < s && entry.last < s);
    entry.changed_at = rejections.ticket();
    if confirmed || unchanged_since {
        entry.rejected = false;
    }
}

/// Waits (up to [GROUP_GONE_WAIT]) until process group `pgid` is gone; 0 = none was started.
async fn group_gone(pgid: u32) {
    let until = tokio::time::Instant::now() + GROUP_GONE_WAIT;
    while pgid != 0 && crate::process::group_exists(pgid) && tokio::time::Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

impl Drop for CredentialChange {
    fn drop(&mut self) {
        self.close(false);
    }
}

#[cfg(test)]
mod rejection_tests {
    use std::sync::Arc;

    use super::Rejections;

    /// Lane P review r2 P1: a probe's confirmed sign-in clears a refusal only when nothing newer
    /// happened between the check's start and its close: no turn result, no other change.
    #[test]
    fn a_confirmed_check_clears_a_refusal_only_when_nothing_newer_happened() {
        let refused = |r: &Arc<Rejections>| {
            let t = r.ticket();
            assert!(r.report("codex", t, true));
        };
        // Nothing newer: cleared.
        let r = Arc::new(Rejections::default());
        refused(&r);
        let since = r.ticket();
        r.begin_change("codex").finish_confirmed_since(since);
        assert!(!r.contains("codex"));
        // A turn refused after the check began (before its change opened) wins.
        let r = Arc::new(Rejections::default());
        refused(&r);
        let since = r.ticket();
        refused(&r);
        r.begin_change("codex").finish_confirmed_since(since);
        assert!(r.contains("codex"));
        // Another credential change that closed unconfirmed after the check began wins.
        let r = Arc::new(Rejections::default());
        refused(&r);
        let since = r.ticket();
        let other = r.begin_change("codex");
        let mine = r.begin_change("codex");
        other.finish(false);
        mine.finish_confirmed_since(since);
        assert!(r.contains("codex"));
        // Another change still open at the close wins too.
        let r = Arc::new(Rejections::default());
        refused(&r);
        let since = r.ticket();
        let other = r.begin_change("codex");
        r.begin_change("codex").finish_confirmed_since(since);
        assert!(r.contains("codex"));
        other.finish(false);
        assert!(r.contains("codex"));
    }

    /// API-key final review P1: a change dropped while its Codex group still runs (an aborted
    /// flow, a dropped factory, a timed-out logout) stays open until the group is gone.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_dropped_change_stays_open_until_its_codex_group_is_gone() {
        use crate::process::{ChildProcess, Launch};
        let r = Arc::new(Rejections::default());
        let mut child = ChildProcess::spawn(&Launch::new("/bin/sleep").arg("30")).unwrap();
        let mut change = r.begin_change("codex");
        change.watch(child.pid());
        drop(change);
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let t = r.ticket();
        assert!(!r.report("codex", t, true), "the group still runs");
        child.kill_group();
        let _ = child.terminate_group().await;
        let mut closed = false;
        for _ in 0..100 {
            let t = r.ticket();
            if r.report("codex", t, true) {
                closed = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert!(closed, "the change closes once the group is gone");
    }

    /// Results apply in ticket order (review r1 P1) and a turn overlapping a credential change
    /// counts for nothing on either side of the write (review r2 and r3 P1).
    #[test]
    fn only_turns_wholly_outside_a_credential_change_count_and_the_newest_wins() {
        let r = Arc::new(Rejections::default());
        let older = r.ticket();
        let newer = r.ticket();
        // The newer turn is refused; the older one finishing later cannot clear it.
        assert!(r.report("codex", newer, true));
        assert!(!r.report("codex", older, false));
        assert!(r.contains("codex"));
        assert!(!r.contains("codex_2"));
        // A turn started after the refusal and completing clears it.
        let later = r.ticket();
        assert!(r.report("codex", later, false));
        assert!(!r.contains("codex"));
        let refused = r.ticket();
        assert!(r.report("codex", refused, true));

        // A sign-in: a turn from before it, one ending while it runs, one starting while it
        // runs and ending after it. None of them counts, whichever key it used.
        let before = r.ticket();
        let change = r.begin_change("codex");
        let during = r.ticket();
        assert!(
            !r.report("codex", before, true),
            "ends while the change is open"
        );
        change.finish(true);
        assert!(!r.contains("codex"), "a confirmed sign-in clears the mark");
        assert!(
            !r.report("codex", during, true),
            "started before the change closed"
        );
        assert!(!r.report("codex", before, false));
        assert!(!r.contains("codex"));
        // A turn after the sign-in counts.
        let after = r.ticket();
        assert!(r.report("codex", after, true));
        assert!(r.contains("codex"));

        // A change that ends unconfirmed (failed, cancelled, dropped) keeps the mark but still
        // fences off the turns that overlapped it.
        let overlapping = r.ticket();
        drop(r.begin_change("codex"));
        assert!(r.contains("codex"));
        assert!(!r.report("codex", overlapping, false));
        assert!(r.contains("codex"));
        // Two changes at once: closed only when both are.
        let a = r.begin_change("codex");
        let b = r.begin_change("codex");
        a.finish(true);
        let t = r.ticket();
        assert!(!r.report("codex", t, true), "one change still open");
        b.finish(false);
        let t = r.ticket();
        assert!(r.report("codex", t, true));
    }

    /// Sign-in final review P2: an aborted flow's Codex that outlived the wait holds off the
    /// next sign-in and logout until its group is gone.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_lingering_sign_in_codex_holds_off_the_next_credential_change() {
        use crate::process::{ChildProcess, Launch};
        let slot = super::Slot::default();
        assert!(!slot.writer_lingers());
        let mut child = ChildProcess::spawn(&Launch::new("/bin/sleep").arg("30")).unwrap();
        *super::lock(&slot.lingering) = Some(child.pid());
        assert!(slot.writer_lingers());
        let _ = child.terminate_group().await;
        let mut free = false;
        for _ in 0..100 {
            if !slot.writer_lingers() {
                free = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert!(free, "free once the group is gone");
        assert!(super::lock(&slot.lingering).is_none());
    }
}

#[derive(Default)]
struct Slot {
    /// Serializes start, cancel and logout for the instance.
    op: tokio::sync::Mutex<()>,
    flow: Mutex<Option<Flow>>,
    /// Process group of an aborted flow's Codex that was still running after the wait: no new
    /// sign-in or logout runs on the instance until it is gone (sign-in final review P2).
    lingering: Mutex<Option<u32>>,
}

struct Flow {
    id: String,
    updates: mpsc::UnboundedSender<ProviderAuthState>,
    stop: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
    /// The API key, handed over once by `respond` (API-key flows only).
    key: Option<oneshot::Sender<String>>,
    /// Process group of the flow's Codex once started (0 before): after an abort the slot waits
    /// for it before the next flow or logout runs.
    group: Arc<std::sync::atomic::AtomicU32>,
    /// Where Codex's login server waits for the browser (ChatGPT browser sign-in only), for
    /// `complete`; `completing` while a pasted address is being sent.
    callback: Option<crate::auth_callback::LoopbackCallback>,
    completing: bool,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Slot {
    /// A state for the flow while it is still the active one.
    fn publish(&self, id: &str, state: ProviderAuthState) {
        if let Some(flow) = lock(&self.flow).as_ref()
            && flow.id == id
        {
            let _ = flow.updates.send(state);
        }
    }

    /// The flow's own end: its terminal state, then its sender closes.
    fn finish(&self, id: &str, end: ProviderAuthState) {
        let mut flow = lock(&self.flow);
        if flow.as_ref().is_some_and(|f| f.id == id)
            && let Some(f) = flow.take()
        {
            let _ = f.updates.send(end);
        }
    }

    /// Ends the active flow for a canceller (only the one named, when `expected` is given):
    /// it is removed so it publishes nothing more, `last` is its terminal state on its stream (if
    /// any), its sender closes, and its Codex has ended when this returns. `Err` when the named
    /// flow is not the active one; `Ok(false)` when there was none.
    async fn end(
        &self,
        expected: Option<&str>,
        last: Option<ProviderAuthState>,
        grace: Duration,
    ) -> Result<bool, ()> {
        let flow = {
            let mut slot = lock(&self.flow);
            match (slot.as_ref(), expected) {
                (Some(f), Some(id)) if f.id != id => return Err(()),
                (None, Some(_)) => return Err(()),
                (None, None) => return Ok(false),
                _ => {}
            }
            slot.take()
        };
        let Some(Flow {
            updates,
            stop,
            task,
            group,
            ..
        }) = flow
        else {
            return Ok(false);
        };
        if let Some(last) = last {
            let _ = updates.send(last);
        }
        drop(updates);
        if let Some(stop) = stop {
            let _ = stop.send(());
        }
        if let Some(mut task) = task
            && tokio::time::timeout(grace, &mut task).await.is_err()
        {
            // Dropping the flow kills its Codex process group; it is gone before the next flow
            // or a logout may run.
            task.abort();
            let _ = task.await;
            let pgid = group.load(std::sync::atomic::Ordering::SeqCst);
            group_gone(pgid).await;
            if pgid != 0 && crate::process::group_exists(pgid) {
                *lock(&self.lingering) = Some(pgid);
            }
        }
        Ok(true)
    }

    /// Whether an aborted flow's Codex may still be writing the instance's credentials.
    fn writer_lingers(&self) -> bool {
        let mut lingering = lock(&self.lingering);
        match *lingering {
            Some(pgid) if crate::process::group_exists(pgid) => true,
            _ => {
                *lingering = None;
                false
            }
        }
    }
}

impl Drop for AuthFlows {
    /// The factory is gone: every flow's Codex ends with it.
    fn drop(&mut self) {
        for slot in lock(&self.slots).values() {
            if let Some(mut flow) = lock(&slot.flow).take()
                && let Some(task) = flow.task.take()
            {
                task.abort();
            }
        }
    }
}

/// v1 Codex sign-in methods (CodexChatGptAuth.ts:820-832 names "Sign in with ChatGPT"), with
/// Codex's device-code login added; the account's email names the ChatGPT method when known.
pub fn methods(email: Option<String>) -> Vec<ProviderAuthMethod> {
    vec![
        ProviderAuthMethod {
            id: METHOD_CHATGPT.into(),
            account_email: email.clone(),
            can_remove: None,
            name: "Sign in with ChatGPT".into(),
            description: email.map(|e| format!("Reconnect {e}.")),
            r#type: ProviderAuthMethodType::Agent,
        },
        ProviderAuthMethod {
            id: METHOD_DEVICE_CODE.into(),
            account_email: None,
            can_remove: None,
            name: "Sign in with a device code".into(),
            description: Some(
                "Open the sign-in page on any device and enter a one-time code.".into(),
            ),
            r#type: ProviderAuthMethodType::Agent,
        },
        ProviderAuthMethod {
            id: METHOD_API_KEY.into(),
            account_email: None,
            can_remove: None,
            name: "OpenAI API key".into(),
            description: Some(
                "Paste an API key from the OpenAI platform. Codex keeps it in this instance's home."
                    .into(),
            ),
            r#type: ProviderAuthMethodType::Credentials,
        },
    ]
}

/// A v1 provider-auth state for this instance (credentials owned by Codex).
fn state(
    instance: &ProviderInstanceId,
    phase: ProviderAuthPhase,
    flow_id: Option<&str>,
    expires_at: Option<&str>,
    message: &str,
    interaction: Option<ProviderAuthInteraction>,
) -> ProviderAuthState {
    let authorization_url = match &interaction {
        Some(ProviderAuthInteraction::Browser { url, .. })
        | Some(ProviderAuthInteraction::DeviceCode { url, .. }) => Some(url.clone()),
        _ => None,
    };
    ProviderAuthState {
        instance_id: instance.clone(),
        phase,
        flow_id: flow_id.map(str::to_string),
        authorization_url,
        expires_at: expires_at.map(str::to_string),
        message: Some(message.into()),
        methods: Some(methods(None)),
        interaction: Some(interaction),
        credential_owner: Some(CredentialOwner::Provider),
        loopback_relay: None,
        failure: None,
    }
}

/// A short-lived app-server in the instance's home.
struct Codex {
    child: ChildProcess,
    conn: Connection,
    inbound: mpsc::UnboundedReceiver<Inbound>,
}

impl Codex {
    async fn open(options: &CodexEngineOptions, target: &ProviderTarget) -> Result<Self, String> {
        Self::open_watching(options, target, None, None, |_| {}).await
    }

    async fn open_watching(
        options: &CodexEngineOptions,
        target: &ProviderTarget,
        deadline: Option<Instant>,
        mut stopped: Option<&mut oneshot::Receiver<()>>,
        mut watch: impl FnMut(u32),
    ) -> Result<Self, String> {
        let (launch, effective) = Self::launch(options, target)?;
        let mut attempts = crate::program_fallback::ProgramAttempts::new(&launch);
        while let Some(candidate) = attempts.next() {
            if let Some(stop) = stopped.as_mut()
                && !matches!(stop.try_recv(), Err(oneshot::error::TryRecvError::Empty))
            {
                return Err(CANCELLED.into());
            }
            if deadline.is_some_and(|until| Instant::now() >= until) {
                return Err(EXPIRED.into());
            }
            let codex = match Self::spawn_launch(&effective, &candidate).await {
                Ok(codex) => codex,
                Err(_) => {
                    attempts.failed("could not start");
                    continue;
                }
            };
            watch(codex.pgid());
            // The credential writer stays fenced during cleanup, including cancellation.
            // Never replace its watched group until the previous one is gone.
            let until = Instant::now() + CALL_TIMEOUT;
            let until = deadline.map_or(until, |d| d.min(until));
            let params = InitializeParams::goat(&effective.client_version);
            let init = tokio::select! {
                biased;
                _ = async {
                    if let Some(stop) = stopped.as_mut() { (&mut **stop).await.ok(); }
                    else { std::future::pending::<()>().await; }
                } => {
                    codex.close().await;
                    return Err(CANCELLED.into());
                },
                answer = timeout_at(until, codex.conn.request_value(methods::INITIALIZE, &params)) => answer,
            };
            if matches!(init, Ok(Ok(_))) {
                attempts.started();
                if codex
                    .conn
                    .notify(methods::INITIALIZED, &Value::Null)
                    .is_ok()
                {
                    return Ok(codex);
                }
            }
            let ended = codex.close().await;
            if matches!(init, Ok(Err(CallError::Closed))) {
                attempts.failed("connection closed during startup");
                if ended {
                    continue;
                }
            }
            if deadline.is_some_and(|d| Instant::now() >= d) {
                return Err(EXPIRED.into());
            }
            return Err(format!("{FAILED}{}", attempts.tried_suffix()));
        }
        Err(format!("{FAILED}{}", attempts.tried_suffix()))
    }

    fn launch(
        options: &CodexEngineOptions,
        target: &ProviderTarget,
    ) -> Result<(crate::process::Launch, CodexEngineOptions), String> {
        let layout = instance_layout(options, Some(target));
        if let Some(layout) = &layout {
            materialize(layout)?;
        }
        let effective = instance_options(options, target.launch.as_ref());
        let mut launch = base_launch(
            &effective,
            &effective.program,
            std::env::temp_dir(),
            layout.as_ref(),
        );
        fence::set(&mut launch, options, Some(target), Purpose::Helper)?;
        Ok((launch, effective))
    }

    async fn spawn_launch(
        options: &CodexEngineOptions,
        launch: &crate::process::Launch,
    ) -> Result<Self, String> {
        let mut child = (ChildProcess::start(launch).await).map_err(|_| FAILED.to_string())?;
        let (Some(stdin), Some(stdout)) = (child.take_stdin(), child.take_stdout()) else {
            child.kill_group();
            return Err(FAILED.into());
        };
        let (conn, inbound) =
            Connection::start_with(stdin, stdout, None, options.transport.clone());
        Ok(Self {
            child,
            conn,
            inbound,
        })
    }

    async fn call(&self, method: &str, params: Value) -> Option<Value> {
        timeout_at(
            Instant::now() + CALL_TIMEOUT,
            self.conn.request_value(method, &params),
        )
        .await
        .ok()?
        .ok()
    }

    async fn call_result(&self, method: &str, params: Value) -> Result<Value, CallFailure> {
        match timeout_at(
            Instant::now() + CALL_TIMEOUT,
            self.conn.request_value(method, &params),
        )
        .await
        {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(CallError::Rpc(rpc))) => Err(CallFailure::Rpc {
                code: rpc.code,
                message: rpc.message,
            }),
            Ok(Err(CallError::Deadline { .. })) | Err(_) => Err(CallFailure::Timeout),
            Ok(Err(err)) => Err(CallFailure::Transport(err.to_string())),
        }
    }

    /// The signed-in account's email, if the instance has a ChatGPT account.
    async fn account_email(&self) -> Option<String> {
        let account = self.call(methods::ACCOUNT_READ, json!({})).await?;
        let account = account.get("account")?;
        (account.get("type")?.as_str()? == "chatgpt")
            .then(|| account.get("email")?.as_str().map(str::to_string))
            .flatten()
            .filter(|e| !e.is_empty())
    }

    /// Whether the instance has any account after a login.
    async fn signed_in(&self) -> bool {
        self.call(methods::ACCOUNT_READ, json!({}))
            .await
            .and_then(|a| a.get("account").map(|a| !a.is_null()))
            .unwrap_or(false)
    }

    async fn close(mut self) -> bool {
        self.conn.close_input();
        self.child.terminate_group().await;
        !self.child.group_alive()
    }

    fn pgid(&self) -> u32 {
        self.child.pid()
    }
}

enum CallFailure {
    Timeout,
    Transport(String),
    Rpc { code: i64, message: String },
}

#[path = "auth_flows.rs"]
mod flows;
