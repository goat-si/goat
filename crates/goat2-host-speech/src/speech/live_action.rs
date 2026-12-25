//! Server-only interface. Wire data never constructs a principal or a grant.
use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::{
    LiveV2Code, LiveV2Features, LiveV2Id, LiveV2Input, LiveV2Notice, LiveV2Scope, LiveV2Work,
};
use tokio::sync::mpsc;

use super::SpeechService;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LivePrincipal {
    pub subject: LiveV2Id,
    pub connection: LiveV2Id,
    pub session: LiveV2Id,
    pub epoch: LiveV2Id,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveScope {
    pub principal: LivePrincipal,
    pub revision: u32,
    pub selected: LiveV2Id,
    pub target: LiveV2Id,
    pub host: LiveV2Id,
    pub project: Option<LiveV2Id>,
    pub kind: LiveV2Scope,
}

impl LiveScope {
    /// Check against the latest server binding. Recheck permission at commit time too.
    pub fn check(&self, caller: &LivePrincipal, revision: u32) -> LiveResult<()> {
        if &self.principal != caller {
            return Err(LiveV2Code::NotAllowed);
        }
        if self.revision != revision {
            return Err(LiveV2Code::ScopeChanged);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LivePermission {
    Read,
    Propose,
    Decide,
    Cancel,
    Subscribe,
    Type,
    SaveSummary,
}

#[derive(Debug)]
pub enum LiveRead {
    Find(LiveV2Input),
    Open(LiveV2Id),
    Observe(LiveV2Id),
    CheckWork(LiveV2Id),
}

#[derive(Debug)]
pub enum LiveUpdate {
    Work(LiveV2Work),
    Notice(LiveV2Notice),
    /// A gap requires a fresh, authorized read.
    Resync,
}

pub type LiveResult<T> = Result<T, LiveV2Code>;

/// A person's answer to one approval request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LiveDecision {
    Decline,
    /// The digest of the payload that was on screen. The port refuses an approval that names none.
    Approve(Option<LiveV2Id>),
}

/// Producers must stop on receiver drop. On revocation invalidate the binding,
/// close the sender and discard queued data before forwarding any more events.
pub struct LiveSubscription {
    updates: mpsc::Receiver<LiveUpdate>,
    context: Option<futures_util::future::BoxFuture<'static, LiveResult<Vec<LiveContextItem>>>>,
}

/// Redacted, server-selected history. Only conversational roles are representable.
pub struct LiveContextItem {
    pub role: goat2_contracts::LiveV2Role,
    pub text: String,
}

impl LiveSubscription {
    pub fn channel() -> (mpsc::Sender<LiveUpdate>, Self) {
        let (tx, rx) = mpsc::channel(32);
        (
            tx,
            Self {
                updates: rx,
                context: None,
            },
        )
    }

    /// Keep the read attached to the authorized subscription, including through
    /// transport wrappers. No history is read for STT or on a scope change.
    pub fn with_initial_context(
        mut self,
        read: impl Future<Output = LiveResult<Vec<LiveContextItem>>> + Send + 'static,
    ) -> Self {
        self.context = Some(Box::pin(read));
        self
    }

    pub async fn initial_context(&mut self) -> LiveResult<Vec<LiveContextItem>> {
        match self.context.take() {
            Some(read) => read.await,
            None => Ok(Vec::new()),
        }
    }

    pub async fn recv(&mut self) -> Option<LiveUpdate> {
        let update = self.updates.recv().await?;
        // A closed mpsc receiver otherwise drains pending observations even
        // after its owner has revoked the connection and dropped the sender.
        if self.updates.is_closed() {
            return None;
        }
        Some(update)
    }
}

/// Implementors own the current binding and revalidate it on every operation.
/// Resolving a new scope invalidates pending approvals. Never transfer accepted jobs
/// to a new target. A decision consumes one subject-, scope- and argument-bound
/// request. Event IDs are idempotency keys, never authority.
#[async_trait]
pub trait LiveActionPort: Send + Sync {
    async fn resolve(
        &self,
        principal: &LivePrincipal,
        revision: u32,
        target: &LiveV2Id,
    ) -> LiveResult<LiveScope>;
    async fn authorize(&self, scope: &LiveScope, operation: LivePermission) -> LiveResult<()>;
    async fn capabilities(&self, scope: &LiveScope) -> LiveResult<LiveV2Features>;
    async fn read(&self, scope: &LiveScope, request: LiveRead) -> LiveResult<LiveV2Work>;
    async fn propose(
        &self,
        scope: &LiveScope,
        event: &LiveV2Id,
        goal: &LiveV2Input,
    ) -> LiveResult<LiveV2Work>;
    async fn decide(
        &self,
        scope: &LiveScope,
        event: &LiveV2Id,
        request: &LiveV2Id,
        decision: LiveDecision,
    ) -> LiveResult<LiveV2Work>;
    async fn cancel(
        &self,
        scope: &LiveScope,
        event: &LiveV2Id,
        job: &LiveV2Id,
    ) -> LiveResult<LiveV2Work>;
    async fn subscribe(&self, scope: &LiveScope) -> LiveResult<LiveSubscription>;
    /// Release observations, pending approvals and subscriptions, preserving accepted jobs.
    async fn disconnect(&self, principal: &LivePrincipal);
    /// Whether what a chat holds may go to a voice vendor (a provider instance or a reserved
    /// `live-voice:` id). `target` is `thread:<id>` or `bot:<id>`. A port that does not answer
    /// refuses.
    fn may_send_to_vendor(&self, _target: &str, _receiver: &str) -> bool {
        false
    }
    /// Whether text a page writes may go to the vendor. It can quote any chat of this host, and of
    /// other machines when `linked`. A port that does not answer refuses.
    fn may_send_page_text(&self, _receiver: &str, _linked: bool) -> bool {
        false
    }
    /// Whether a person allowed every Google Workspace app for the vendor, so that chats this host
    /// cannot check may go there too, also those of a machine linked later. A port that does not
    /// answer refuses.
    fn may_quote_linked_chats(&self, _receiver: &str) -> bool {
        false
    }
    /// Differs once the answer of [Self::may_send_page_text] or [Self::may_quote_linked_chats] can
    /// have changed during a call.
    fn transfer_changes(&self) -> (u64, usize) {
        (0, 0)
    }
    async fn save_summary(
        &self,
        _scope: &LiveScope,
        _event: &LiveV2Id,
        _summary: &LiveV2Input,
    ) -> LiveResult<()> {
        Err(LiveV2Code::NotAllowed)
    }
}

impl SpeechService {
    pub fn attach_live_action_port(
        &self,
        port: Arc<dyn LiveActionPort>,
    ) -> Result<(), Arc<dyn LiveActionPort>> {
        self.live_action.set(port)
    }

    /// [LiveActionPort::may_send_to_vendor] for a session's chat. A service without a host behind
    /// it knows no chats.
    pub(crate) fn may_voice(
        &self,
        thread: Option<&str>,
        bot: Option<&str>,
        receiver: &str,
    ) -> bool {
        self.may_voice_all(super::realtime::live_targets(thread, bot), receiver)
    }

    /// [Self::may_voice] for every one of these targets.
    pub(crate) fn may_voice_all(
        &self,
        targets: impl IntoIterator<Item = String>,
        receiver: &str,
    ) -> bool {
        self.live_action.get().is_none_or(|port| {
            targets
                .into_iter()
                .all(|target| port.may_send_to_vendor(&target, receiver))
        })
    }

    pub fn live_action_port(&self) -> Option<Arc<dyn LiveActionPort>> {
        self.live_action.get().cloned()
    }

    pub async fn live_action_capabilities(&self, scope: &LiveScope) -> LiveResult<LiveV2Features> {
        let Some(port) = self.live_action_port() else {
            return Ok(LiveV2Features {
                can_type: false,
                can_save_summary: false,
                work_scopes: vec![],
                observations: vec![],
                playback_feedback: false,
            });
        };
        port.capabilities(scope).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(value: &str) -> LiveV2Id {
        LiveV2Id::new(value).unwrap()
    }

    fn scope() -> LiveScope {
        LiveScope {
            principal: LivePrincipal {
                subject: id("subject"),
                connection: id("conn"),
                session: id("s"),
                epoch: id("e"),
            },
            revision: 2,
            selected: id("ui"),
            target: id("job"),
            host: id("host"),
            project: None,
            kind: LiveV2Scope::Thread,
        }
    }

    #[tokio::test]
    async fn live_action_unregistered_is_inactive() {
        let dir = tempfile::tempdir().unwrap();
        let service =
            SpeechService::new_with_env(dir.path().into(), String::new(), None, None, None, None);
        assert!(service.live_action_port().is_none());
        let caps = service.live_action_capabilities(&scope()).await.unwrap();
        assert!(
            !caps.can_type
                && !caps.can_save_summary
                && caps.work_scopes.is_empty()
                && caps.observations.is_empty()
        );
    }

    #[test]
    fn live_action_bound_to_principal_connection_scope_and_epoch() {
        let scope = scope();
        let mut caller = scope.principal.clone();
        assert_eq!(scope.check(&caller, 2), Ok(()));
        assert_eq!(scope.check(&caller, 1), Err(LiveV2Code::ScopeChanged));
        caller.connection = id("other");
        assert_eq!(scope.check(&caller, 2), Err(LiveV2Code::NotAllowed));
        caller = scope.principal.clone();
        caller.epoch = id("stale");
        assert_eq!(scope.check(&caller, 2), Err(LiveV2Code::NotAllowed));
        assert!(LiveV2Id::new("x".repeat(257)).is_none());
        assert!(LiveV2Input::new("   ").is_none());
    }

    #[tokio::test]
    async fn live_action_revocation_drops_pending_updates() {
        let (tx, mut rx) = LiveSubscription::channel();
        tx.try_send(LiveUpdate::Resync).unwrap();
        assert!(matches!(rx.recv().await, Some(LiveUpdate::Resync)));
        tx.try_send(LiveUpdate::Resync).unwrap();
        drop(tx);
        assert!(rx.recv().await.is_none());
    }

    #[test]
    fn live_action_bounded_subscription_ends_on_drop() {
        let (tx, rx) = LiveSubscription::channel();
        for _ in 0..32 {
            tx.try_send(LiveUpdate::Resync).unwrap();
        }
        assert!(matches!(
            tx.try_send(LiveUpdate::Resync),
            Err(mpsc::error::TrySendError::Full(_))
        ));
        drop(rx);
        assert!(tx.is_closed());
    }
}
