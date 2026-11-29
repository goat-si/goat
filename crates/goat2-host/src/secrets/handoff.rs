//! Stage 0: an agent asks a person to finish a step on its browser tab or desktop.
//!
//! Port of GOAT v1 `apps/server/src/preview/PreviewHandoffs.ts` @ 916b5ccc1b2 (owner decision
//! 2026-11-29): a request holds its target for 30 minutes (:44), one open request per tab or
//! desktop control (the dedupe key, :528-540), at most three open per thread (`Handoffs.ts:541`).
//! A person taking the screen marks it opened (:404-436); handing it back completes it, the record
//! first, so a failed write keeps the target held (:317-344); a person's Stop, or the asking turn
//! being stopped or its thread put away, cancels it as the agent's own end so no wake follows
//! (:249-276, :538-560); a request whose target closes or expires is cancelled by the server
//! (:439-470); a restart cancels requests left with nothing held (:600-614).
//!
//! The target (holding a tab, pausing a computer-use control) belongs to the browser and computer
//! use lanes: [HandoffTarget]. The record lives in the thread: [HandoffLedger] (in the host,
//! `request.opened` kind `handoff` and `request.resolved`). v1 re-checked every open request on a 1 s
//! and 15 s timer (:575-596); here the host calls [Handoffs::record_ended], [Handoffs::thread_ended]
//! and [Handoffs::target_changed] from its own events, [Handoffs::expire_due] at the next deadline,
//! and [Handoffs::reconcile] only while a write is owed ([Handoffs::has_owed]).

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::{RequestId, RunId, ThreadId};

use super::requests::{Clock, LedgerError};

/// v1 `REQUEST_MINUTES` (:44): long enough to find the device and finish a sign-in.
pub const REQUEST_MS: i64 = 30 * 60 * 1000;
/// v1 `Handoffs.ts:540-541`: open requests for a person per thread.
pub const MAX_OPEN_PER_THREAD: usize = 3;
/// v1 `SCREEN` (:46): who settled it when a person ended the hold on the screen.
pub const SCREEN_LABEL: &str = "Agent screen";

/// What the request holds (v1 `Target`, :54-56).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Target {
    Browser { tab_id: String },
    Desktop { control_id: String },
}

impl Target {
    /// v1 `browserSessionId` / `DESKTOP_SESSION_PREFIX` (:48-52): one key per held screen.
    pub fn key(&self, thread_id: &ThreadId) -> String {
        match self {
            Self::Browser { tab_id } => {
                format!("browser:{}:{}", encode(thread_id.as_str()), encode(tab_id))
            }
            Self::Desktop { control_id } => format!("desktop:{control_id}"),
        }
    }

    fn noun(&self) -> &'static str {
        match self {
            Self::Browser { .. } => "tab",
            Self::Desktop { .. } => "screen",
        }
    }
}

/// JavaScript `encodeURIComponent`.
fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// v1 `HandoffState` (`handoff.ts:14-22`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoffState {
    Pending,
    Opened,
    Completed,
    Declined,
    Expired,
    Cancelled,
    Failed,
}

impl HandoffState {
    /// v1 `isHandoffPending` (`handoff.ts:78`).
    pub fn is_pending(self) -> bool {
        matches!(self, Self::Pending | Self::Opened)
    }

    fn word(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Opened => "opened",
            Self::Completed => "completed",
            Self::Declined => "declined",
            Self::Expired => "expired",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }
}

/// v1 `HandoffActor` (`handoff.ts:24-29`). An `Agent` end wakes nobody.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Actor {
    Agent { thread_id: ThreadId },
    Client { label: String },
    Server,
}

fn screen() -> Actor {
    Actor::Client {
        label: SCREEN_LABEL.into(),
    }
}

/// A target the screen side resolved for a request (v1 `resolveTarget`, :500-547).
#[derive(Debug, Clone)]
pub struct Resolved {
    pub target: Target,
    pub title: String,
    pub location: String,
}

/// A change on the screen side (v1 `HandoffChanged`, desktop control states).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// A person took the screen.
    Taken,
    /// A person handed it back.
    HandedBack,
    /// A person stopped the agent there.
    Stopped,
    /// It closed, expired or was replaced without the person's say.
    Ended,
}

/// What the tab's viewers are told about a hand back that did not complete (v1 :363-385).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    Expired,
    Answered,
    Unsaved,
}

/// The screen side, owned by the browser lane (tabs) and the computer use lane (desktop).
#[async_trait]
pub trait HandoffTarget: Send + Sync {
    /// The target for a request from `thread_id`: its tab, or its live computer use control.
    /// `Err` carries the agent-facing reason (v1 :504-527).
    async fn resolve(&self, thread_id: &ThreadId, tab_id: Option<&str>)
    -> Result<Resolved, String>;
    /// Holds the target for a person; `false` when it closed or was stopped meanwhile (v1 :115-141).
    async fn hold(
        &self,
        thread_id: &ThreadId,
        target: &Target,
        reason: &str,
        request_id: &RequestId,
    ) -> bool;
    /// Frees it (v1 `release`, :146-154).
    async fn release(&self, thread_id: &ThreadId, target: &Target);
    /// Tells a tab's viewers how a hand back ended (v1 `noteHandBack`).
    async fn note_hand_back(&self, _thread_id: &ThreadId, _target: &Target, _notice: Notice) {}
}

/// A new request's record.
#[derive(Debug, Clone)]
pub struct NewHandoff {
    pub request_id: RequestId,
    pub run_id: RunId,
    pub reason: String,
    pub resolved: Resolved,
    pub expires_at: i64,
}

/// An open request as the thread holds it.
#[derive(Debug, Clone)]
pub struct OpenRecord {
    pub request_id: RequestId,
    pub key: String,
}

/// Whether the turn that asked is still live (v1 `askerState`, :281-293).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asker {
    Live,
    Stopped,
}

/// The thread's records of hand-off requests.
#[async_trait]
pub trait HandoffLedger: Send + Sync {
    /// The thread's open hand-off requests (v1 `createUnlocked` pending scan).
    async fn open_requests(&self, thread_id: &ThreadId) -> Result<Vec<OpenRecord>, LedgerError>;
    /// Opens the request (`request.opened` kind `handoff`).
    async fn open(&self, thread_id: &ThreadId, request: &NewHandoff) -> Result<(), LedgerError>;
    /// The request's stored state; `None` when it is gone.
    async fn read(
        &self,
        thread_id: &ThreadId,
        request_id: &RequestId,
    ) -> Result<Option<HandoffState>, LedgerError>;
    /// Moves an open request to `state` (only ever from an open state; an ended one keeps its
    /// state). `retry`: a repeat of a write that failed, so it needs a fresh command id (v1
    /// :204-206).
    async fn transition(
        &self,
        thread_id: &ThreadId,
        request_id: &RequestId,
        state: HandoffState,
        actor: &Actor,
        retry: bool,
    ) -> Result<(), LedgerError>;
    /// Whether the asking turn is live or was stopped by a person / its thread put away.
    async fn asker(&self, thread_id: &ThreadId, run_id: &RunId) -> Result<Asker, LedgerError>;
    /// Every open hand-off request on this machine, for the restart sweep (v1 :600-614).
    async fn all_open(&self) -> Result<Vec<(ThreadId, RequestId)>, LedgerError>;
}

/// v1 `HandoffError` / `OrchestratorMcpFailure` reasons this service raises.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HandoffError {
    #[error("{0}")]
    InvalidRequest(String),
    #[error("Ask from a running turn of this thread.")]
    ParentNotActive,
    #[error("This thread already has three open requests for a person.")]
    LimitReached,
    #[error("The hand back was not saved. Try again.")]
    Unavailable,
    #[error("This request expired; the screen is free again.")]
    Expired,
    #[error("{0}")]
    Conflict(String),
}

/// The agent-facing result of a request (v1 `PreviewRequestHandoffResult`).
#[derive(Debug, Clone)]
pub struct Requested {
    pub request_id: RequestId,
    pub expires_at: i64,
    pub target: Target,
    pub message: String,
}

#[derive(Debug, Clone)]
struct Entry {
    thread_id: ThreadId,
    request_id: RequestId,
    run_id: RunId,
    reason: String,
    target: Target,
    expires_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Owed {
    HandedBack,
    Stopped,
}

#[derive(Default)]
struct Inner {
    /// By target key. In memory, like the holds it mirrors.
    pending: HashMap<String, Entry>,
    /// Ends a person chose whose record has not taken them yet (v1 `owed`, :156-165).
    owed: HashMap<RequestId, (Entry, Owed)>,
}

/// The stage 0 service (v1 `PreviewHandoffs`).
pub struct Handoffs {
    ledger: Arc<dyn HandoffLedger>,
    target: Arc<dyn HandoffTarget>,
    now: Clock,
    inner: tokio::sync::Mutex<Inner>,
}

impl std::fmt::Debug for Handoffs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Handoffs").finish_non_exhaustive()
    }
}

fn format_time(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .unwrap_or_default()
}

impl Handoffs {
    pub fn new(ledger: Arc<dyn HandoffLedger>, target: Arc<dyn HandoffTarget>, now: Clock) -> Self {
        Self {
            ledger,
            target,
            now,
            inner: tokio::sync::Mutex::new(Inner::default()),
        }
    }

    /// v1 `cancelOrphans` (:600-614): a restart dropped every hold, so the open requests it left
    /// are cancelled by the server. Run once at start, before any request.
    pub async fn cancel_orphans(&self) {
        let inner = self.inner.lock().await;
        let open = match self.ledger.all_open().await {
            Ok(open) => open,
            Err(_) => {
                tracing::warn!("orphaned screen handoffs remain");
                return;
            }
        };
        for (thread_id, request_id) in open {
            if inner.owed.contains_key(&request_id)
                || inner.pending.values().any(|e| e.request_id == request_id)
            {
                continue;
            }
            let _ = self
                .ledger
                .transition(
                    &thread_id,
                    &request_id,
                    HandoffState::Cancelled,
                    &Actor::Server,
                    false,
                )
                .await;
        }
    }

    /// v1 `request` (:549-598). `run_id` is the thread's active run, if any.
    pub async fn request(
        &self,
        thread_id: &ThreadId,
        run_id: Option<&RunId>,
        reason: &str,
        tab_id: Option<&str>,
    ) -> Result<Requested, HandoffError> {
        let run_id = run_id.ok_or(HandoffError::ParentNotActive)?;
        let reason = reason.trim();
        if reason.is_empty() || reason.encode_utf16().count() > 500 {
            return Err(HandoffError::InvalidRequest(
                "Give the person one step of at most 500 characters.".into(),
            ));
        }
        let resolved = self
            .target
            .resolve(thread_id, tab_id)
            .await
            .map_err(HandoffError::InvalidRequest)?;
        let key = resolved.target.key(thread_id);
        let mut inner = self.inner.lock().await;
        let open = self
            .ledger
            .open_requests(thread_id)
            .await
            .map_err(|_| HandoffError::Unavailable)?;
        // Asked again while it waits: the same request, and its hold stands (v1 :585-586).
        if let Some(existing) = open.iter().find(|r| r.key == key)
            && let Some(entry) = inner
                .pending
                .get(&key)
                .filter(|e| e.request_id == existing.request_id)
        {
            return Ok(self.requested(entry));
        }
        if open.len() >= MAX_OPEN_PER_THREAD {
            return Err(HandoffError::LimitReached);
        }
        let entry = Entry {
            thread_id: thread_id.clone(),
            request_id: RequestId::new(format!("handoff:{}", uuid::Uuid::new_v4())),
            run_id: run_id.clone(),
            reason: reason.to_owned(),
            target: resolved.target.clone(),
            expires_at: (self.now)() + REQUEST_MS,
        };
        self.ledger
            .open(
                thread_id,
                &NewHandoff {
                    request_id: entry.request_id.clone(),
                    run_id: run_id.clone(),
                    reason: entry.reason.clone(),
                    resolved,
                    expires_at: entry.expires_at,
                },
            )
            .await
            .map_err(|_| HandoffError::Unavailable)?;
        // An earlier request whose end is still queued: its hold gives way to this one (v1 :587-591).
        if let Some(previous) = inner.pending.remove(&key) {
            inner.owed.remove(&previous.request_id);
            self.target
                .release(&previous.thread_id, &previous.target)
                .await;
        }
        inner.pending.insert(key.clone(), entry.clone());
        if self
            .target
            .hold(thread_id, &entry.target, &entry.reason, &entry.request_id)
            .await
        {
            return Ok(self.requested(&entry));
        }
        // The tab closed or a person stopped it in between (v1 :594-597).
        self.stop(&mut inner, &key, entry).await;
        Err(HandoffError::InvalidRequest(
            "That tab closed or was stopped before a person could be asked.".into(),
        ))
    }

    fn requested(&self, entry: &Entry) -> Requested {
        let noun = entry.target.noun();
        Requested {
            request_id: entry.request_id.clone(),
            expires_at: entry.expires_at,
            target: entry.target.clone(),
            // v1 :601-604, verbatim.
            message: format!(
                "A person was asked: {} Do not act on this {noun} until they hand it back; your input there is refused meanwhile. End this turn now. GOAT wakes this thread when they hand it back, decline, or the request expires at {}. Then observe again before acting.",
                entry.reason,
                format_time(entry.expires_at)
            ),
        }
    }

    /// Frees the screen side (v1 `end`, :232-236).
    async fn end(&self, inner: &mut Inner, key: &str, entry: &Entry) {
        inner.pending.remove(key);
        self.target.release(&entry.thread_id, &entry.target).await;
    }

    /// The stored end, or `None` while it still waits; a record that is gone reads as cancelled
    /// and any read failure as still waiting (v1 `storedEnd`, :167-178).
    async fn stored_end(&self, entry: &Entry) -> Option<HandoffState> {
        match self.ledger.read(&entry.thread_id, &entry.request_id).await {
            Ok(Some(state)) if state.is_pending() => None,
            Ok(Some(state)) => Some(state),
            Ok(None) => Some(HandoffState::Cancelled),
            Err(_) => None,
        }
    }

    /// v1 `transition` (:180-217): writes the end, returns how the record ended (an answer or the
    /// deadline may have come first). Fails only while the record still waits.
    async fn transition(
        &self,
        entry: &Entry,
        state: HandoffState,
        actor: &Actor,
        retry: bool,
    ) -> Result<HandoffState, HandoffError> {
        if retry && let Some(before) = self.stored_end(entry).await {
            return Ok(before);
        }
        if self
            .ledger
            .transition(&entry.thread_id, &entry.request_id, state, actor, retry)
            .await
            .is_err()
        {
            tracing::warn!(request_id = %entry.request_id, "a screen handoff end was not recorded");
        }
        self.stored_end(entry)
            .await
            .ok_or(HandoffError::Unavailable)
    }

    /// v1 `settle` (:219-229): an end a person chose, owed until the record takes it. A hand back
    /// after the deadline is the deadline's (v1 sweeps it to expired first); a Stop stays the
    /// agent's own end even past it (v1 `holdExpiry`, :231-234).
    async fn settle(
        &self,
        inner: &mut Inner,
        entry: &Entry,
        end: Owed,
    ) -> Result<HandoffState, HandoffError> {
        let retry = inner.owed.contains_key(&entry.request_id);
        let (state, actor) = match end {
            Owed::HandedBack if (self.now)() >= entry.expires_at => {
                (HandoffState::Expired, Actor::Server)
            }
            Owed::HandedBack => (HandoffState::Completed, screen()),
            Owed::Stopped => (
                HandoffState::Cancelled,
                Actor::Agent {
                    thread_id: entry.thread_id.clone(),
                },
            ),
        };
        match self.transition(entry, state, &actor, retry).await {
            Ok(stored) => {
                inner.owed.remove(&entry.request_id);
                Ok(stored)
            }
            Err(error) => {
                inner
                    .owed
                    .insert(entry.request_id.clone(), (entry.clone(), end));
                Err(error)
            }
        }
    }

    /// Ended without the person's say (closed, expired, replaced): recorded once, best effort
    /// (v1 `endUnasked`, :238-248).
    async fn end_unasked(&self, inner: &mut Inner, key: &str, entry: Entry, actor: Actor) {
        inner.owed.remove(&entry.request_id);
        self.end(inner, key, &entry).await;
        let _ = self
            .transition(&entry, HandoffState::Cancelled, &actor, false)
            .await;
    }

    /// A person or the thread stopped it: the screen side ends now, the record once stored
    /// (v1 `stop`, :250-254).
    async fn stop(&self, inner: &mut Inner, key: &str, entry: Entry) {
        self.end(inner, key, &entry).await;
        let _ = self.settle(inner, &entry, Owed::Stopped).await;
    }

    async fn asker(&self, entry: &Entry) -> Option<Asker> {
        self.ledger
            .asker(&entry.thread_id, &entry.run_id)
            .await
            .ok()
    }

    /// v1 `handBackEntry` (:295-326).
    async fn hand_back_entry(
        &self,
        inner: &mut Inner,
        key: &str,
        entry: Entry,
    ) -> Result<(), HandoffError> {
        match self.asker(&entry).await {
            // Nothing is written until the asking turn is known: owed, the target held.
            None => {
                inner
                    .owed
                    .insert(entry.request_id.clone(), (entry.clone(), Owed::HandedBack));
                tracing::warn!(request_id = %entry.request_id, "a hand back waits until its turn can be read");
                Err(HandoffError::Unavailable)
            }
            // A person stopped that turn or put its thread away: the Stop is what ends it.
            Some(Asker::Stopped) => {
                self.stop(inner, key, entry).await;
                Ok(())
            }
            Some(Asker::Live) => {
                let stored = self.settle(inner, &entry, Owed::HandedBack).await?;
                self.end(inner, key, &entry).await;
                match stored {
                    HandoffState::Completed => Ok(()),
                    HandoffState::Expired => Err(HandoffError::Expired),
                    other => Err(HandoffError::Conflict(format!(
                        "This request was already {}; the screen is free again.",
                        other.word()
                    ))),
                }
            }
        }
    }

    /// v1 `handBackAndTell` (:328-350): a hand back nobody waits on; a tab's viewers hear how it
    /// ended when it did not complete.
    async fn hand_back_and_tell(&self, inner: &mut Inner, key: &str, entry: Entry) {
        let (thread_id, target) = (entry.thread_id.clone(), entry.target.clone());
        if let Err(error) = self.hand_back_entry(inner, key, entry).await
            && matches!(target, Target::Browser { .. })
        {
            let notice = match error {
                HandoffError::Expired => Notice::Expired,
                HandoffError::Conflict(_) => Notice::Answered,
                _ => Notice::Unsaved,
            };
            self.target
                .note_hand_back(&thread_id, &target, notice)
                .await;
        }
    }

    /// A person handed the target back from a client (v1 `handBack`, :352-355), by its key.
    pub async fn hand_back(&self, key: &str) -> Result<(), HandoffError> {
        let mut inner = self.inner.lock().await;
        match inner.pending.get(key).cloned() {
            Some(entry) => self.hand_back_entry(&mut inner, key, entry).await,
            None => Ok(()),
        }
    }

    /// The request a key holds, for routing a person's hand back or take over.
    pub async fn request_at(&self, key: &str) -> Option<RequestId> {
        self.inner
            .lock()
            .await
            .pending
            .get(key)
            .map(|e| e.request_id.clone())
    }

    /// The key holding `request_id` of `thread_id`, if any.
    pub async fn key_of(&self, thread_id: &ThreadId, request_id: &RequestId) -> Option<String> {
        self.inner
            .lock()
            .await
            .pending
            .iter()
            .find(|(_, e)| e.thread_id == *thread_id && e.request_id == *request_id)
            .map(|(k, _)| k.clone())
    }

    /// v1 `opened` (:357-379): a person took the screen; repeatable, each its own write.
    async fn opened(&self, entry: &Entry) {
        if self
            .ledger
            .transition(
                &entry.thread_id,
                &entry.request_id,
                HandoffState::Opened,
                &screen(),
                true,
            )
            .await
            .is_err()
        {
            tracing::warn!(request_id = %entry.request_id, "a screen handoff opening was not recorded");
        }
    }

    /// A person took the target (v1 `taken`, :381-384), by its key.
    pub async fn taken(&self, key: &str) {
        let inner = self.inner.lock().await;
        if let Some(entry) = inner.pending.get(key) {
            self.opened(entry).await;
        }
    }

    /// A change on the screen side for `request_id` (v1 `browserChanged` :411-422 and
    /// `desktopEnded` :386-405). A late change of an earlier request leaves a newer one alone.
    pub async fn target_changed(
        &self,
        thread_id: &ThreadId,
        target: &Target,
        request_id: &RequestId,
        change: Change,
    ) {
        let key = target.key(thread_id);
        let mut inner = self.inner.lock().await;
        let Some(entry) = inner
            .pending
            .get(&key)
            .filter(|e| e.request_id == *request_id)
            .cloned()
        else {
            return;
        };
        match change {
            Change::Taken => self.opened(&entry).await,
            Change::HandedBack => self.hand_back_and_tell(&mut inner, &key, entry).await,
            Change::Stopped => self.stop(&mut inner, &key, entry).await,
            Change::Ended => {
                let actor = match target {
                    Target::Browser { .. } => screen(),
                    Target::Desktop { .. } => Actor::Server,
                };
                self.end_unasked(&mut inner, &key, entry, actor).await;
            }
        }
    }

    /// A request's record ended in the thread (an answer, a decline, the deadline): its target is
    /// freed (v1 `recordEnded`, :449-454).
    pub async fn record_ended(&self, request_id: &RequestId, state: HandoffState) {
        if state.is_pending() {
            return;
        }
        let mut inner = self.inner.lock().await;
        inner.owed.remove(request_id);
        let ended: Vec<(String, Entry)> = inner
            .pending
            .iter()
            .filter(|(_, e)| e.request_id == *request_id)
            .map(|(k, e)| (k.clone(), e.clone()))
            .collect();
        for (key, entry) in ended {
            self.end(&mut inner, &key, &entry).await;
        }
    }

    /// The thread was put away, or (with `run_id`) a person stopped that one turn of it
    /// (v1 `threadEnded`, :456-465). A Stop of an earlier turn leaves newer requests held.
    pub async fn thread_ended(&self, thread_id: &ThreadId, run_id: Option<&RunId>) {
        let mut inner = self.inner.lock().await;
        let stopped: Vec<(String, Entry)> = inner
            .pending
            .iter()
            .filter(|(_, e)| e.thread_id == *thread_id && run_id.is_none_or(|r| e.run_id == *r))
            .map(|(k, e)| (k.clone(), e.clone()))
            .collect();
        for (key, entry) in stopped {
            self.stop(&mut inner, &key, entry).await;
        }
    }

    /// The earliest deadline of a held request, for the host's timer.
    pub async fn next_deadline(&self) -> Option<i64> {
        self.inner
            .lock()
            .await
            .pending
            .values()
            .map(|e| e.expires_at)
            .min()
    }

    /// Expires held requests past their deadline (v1 `Handoffs.sweep` via `HandoffExpiry.ts`).
    /// An owed Stop is left to [Self::reconcile], which writes it as the agent's end (v1 :231-234).
    pub async fn expire_due(&self) {
        let now = (self.now)();
        let mut inner = self.inner.lock().await;
        let due: Vec<(String, Entry)> = inner
            .pending
            .iter()
            .filter(|(_, e)| now >= e.expires_at)
            .map(|(k, e)| (k.clone(), e.clone()))
            .collect();
        for (key, entry) in due {
            if matches!(inner.owed.get(&entry.request_id), Some((_, Owed::Stopped))) {
                continue;
            }
            if let Ok(HandoffState::Expired | HandoffState::Cancelled | HandoffState::Completed) =
                self.transition(&entry, HandoffState::Expired, &Actor::Server, false)
                    .await
            {
                inner.owed.remove(&entry.request_id);
                self.end(&mut inner, &key, &entry).await;
            }
        }
    }

    /// Whether an end is owed to the record; the host retries [Self::reconcile] only then.
    pub async fn has_owed(&self) -> bool {
        !self.inner.lock().await.owed.is_empty()
    }

    /// v1 `reconcileRecords` (:467-487): owed Stops first, then every held request against its
    /// record; an owed hand back checks the asking turn itself, so a Stop found now wins over it.
    pub async fn reconcile(&self) {
        let mut inner = self.inner.lock().await;
        let stops: Vec<Entry> = inner
            .owed
            .values()
            .filter(|(_, end)| *end == Owed::Stopped)
            .map(|(e, _)| e.clone())
            .collect();
        for entry in stops {
            let _ = self.settle(&mut inner, &entry, Owed::Stopped).await;
        }
        let held: Vec<(String, Entry)> = inner
            .pending
            .iter()
            .map(|(k, e)| (k.clone(), e.clone()))
            .collect();
        for (key, entry) in held {
            match self.ledger.read(&entry.thread_id, &entry.request_id).await {
                Err(_) => continue,
                Ok(state) if !state.is_some_and(HandoffState::is_pending) => {
                    inner.owed.remove(&entry.request_id);
                    self.end(&mut inner, &key, &entry).await;
                    continue;
                }
                Ok(_) => {}
            }
            if inner.owed.contains_key(&entry.request_id) {
                self.hand_back_and_tell(&mut inner, &key, entry).await;
            } else if self.asker(&entry).await == Some(Asker::Stopped) {
                self.stop(&mut inner, &key, entry).await;
            }
        }
    }
}

#[cfg(test)]
#[path = "handoff_tests.rs"]
mod tests;
