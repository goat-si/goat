//! Live v2 has one recorder per call, including the interval between HTTP and WS.
//! The recorder never waits on a provider, a port operation or a socket write.
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(super) use super::http::Registry;
use super::http::{Attachment, Entry, cancelled, inactive, target_kind};
pub use super::http::{Owner, capabilities, start_http, upgrade};
use axum::extract::ws::Message;
use goat2_contracts::{
    LiveV2ClientFrame as Control, LiveV2Code as Code, LiveV2Features, LiveV2Id as Id, LiveV2Input,
    LiveV2Observation, LiveV2Offer, LiveV2Op as Op, LiveV2ProviderEvent as ProviderEvent,
    LiveV2Role as Role, LiveV2Start, LiveV2Started, LiveV2Transport as Transport, LiveV2Work,
};
use goat2_engine_codex::realtime::{
    ConversationTextRole, RealtimeNotification, ThreadRealtimeInitialItem, is_sideband_unavailable,
};
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, mpsc, watch};
use tokio::task::JoinSet;
use tokio::time::timeout;
use uuid::Uuid;

#[cfg(test)]
use super::ws;
use super::{events::Recorder, gemini, ws::LocalEvent};
#[cfg(test)]
use crate::speech::SpeechSessionConfig;
use crate::speech::live_action::{
    LiveActionPort, LiveDecision, LivePermission, LivePrincipal, LiveResult, LiveScope,
    LiveSubscription, LiveUpdate,
};
use crate::speech::{AudioCaptureKind, AudioCaptureLock, AudioLockOwner, SpeechService};

mod media;
mod startup;
pub(super) mod turns;
mod wire;
use media::Media;
use startup::transport;
pub use wire::{DetachPolicy, SocketCaps};
use wire::{Input, Wire, client};

pub const CAPABILITIES_PATH: &str = "/api/speech/live/v2/capabilities";
pub const SESSIONS_PATH: &str = "/api/speech/live/v2/sessions";
pub const STOP_PATH: &str = "/api/speech/live/v2/sessions/{session_id}/stop";
pub const WS_PATH: &str = "/ws/speech/live/v2/{session_id}";

pub(super) type Cancel = Option<watch::Receiver<bool>>;
type Port = Arc<dyn LiveActionPort>;
pub(super) const MEDIA_QUEUE: usize = 32;
const MAX_ACTIONS: usize = 8;
const MAX_CALLS: usize = 1024;
const MAX_EVENTS: usize = 65536;
const RPC_TIMEOUT: Duration = Duration::from_secs(10);

pub(super) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
fn id(s: impl Into<String>) -> LiveResult<Id> {
    Id::new(s).ok_or(Code::Limit)
}
fn unique() -> LiveResult<Id> {
    id(Uuid::new_v4().simple().to_string())
}

struct Binding {
    scope: LiveScope,
    features: LiveV2Features,
    subscription: Option<LiveSubscription>,
}
async fn resolve(
    port: &Port,
    principal: &LivePrincipal,
    revision: u32,
    target: &Id,
    transport: Transport,
) -> LiveResult<Binding> {
    let expected = target_kind(target)?;
    let scope = port.resolve(principal, revision, target).await?;
    scope.check(principal, revision)?;
    let host = scope.host.as_str();
    let valid_host = host == "local"
        || host
            .strip_prefix("peer:")
            .is_some_and(|node| !node.trim().is_empty());
    if &scope.selected != target || scope.kind != expected || !valid_host {
        return Err(Code::NotAllowed);
    }
    let mut features = port.capabilities(&scope).await?;
    features.work_scopes.retain(|kind| *kind == scope.kind);
    features.can_type &= matches!(
        transport,
        Transport::CodexWebrtc | Transport::GeminiPcm | Transport::XaiPcm
    );
    features.playback_feedback &= transport != Transport::LocalStt;
    let subscription = if !features.work_scopes.is_empty() || !features.observations.is_empty() {
        port.authorize(&scope, LivePermission::Subscribe).await?;
        Some(port.subscribe(&scope).await?)
    } else {
        None
    };
    Ok(Binding {
        scope,
        features,
        subscription,
    })
}

// Covers HTTP cancellation midway through resolution or provider negotiation too.
struct Lease {
    port: Option<Port>,
    principal: LivePrincipal,
}
impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(port) = self.port.take() {
            let principal = self.principal.clone();
            tokio::spawn(async move {
                port.disconnect(&principal).await;
            });
        }
    }
}

/// WebRTC media runs beside the event socket. PCM runs through it and ends with it.
fn outlives_socket(kind: Transport) -> bool {
    matches!(kind, Transport::CodexWebrtc | Transport::OpenaiWebrtc)
}

type Rx<T> = Option<mpsc::Receiver<T>>;
async fn receive<T>(rx: &mut Rx<T>) -> Option<T> {
    match rx {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

pub(super) async fn start(
    service: Arc<SpeechService>,
    owner: Owner,
    req: LiveV2Start,
    cancel: Cancel,
    port: Option<Port>,
) -> LiveResult<LiveV2Started> {
    let kind = transport(&req)?;
    if !capabilities(&service).transports.contains(&kind) {
        return Err(Code::TransportUnavailable);
    }
    let manager = service.live_voice().clone();
    manager.v2.end_detached(&owner).await;
    let permit = manager
        .slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| Code::Overloaded)?;
    let session = id(format!("live-{}", Uuid::new_v4().simple()))?;
    let audio_lock = if owner.remote() {
        None
    } else {
        let owner = AudioLockOwner::current_process(session.as_str(), AudioCaptureKind::LiveVoice);
        Some(
            AudioCaptureLock::try_acquire_in_data_dir(&manager.data_dir, owner)
                .map_err(|_| Code::MicBusy)?,
        )
    };
    let principal = LivePrincipal {
        subject: id(&owner.subject)?,
        connection: id(format!("conn:{}", Uuid::new_v4()))?,
        session: session.clone(),
        epoch: manager.v2.next_epoch()?,
    };
    let mut lease = Lease {
        port,
        principal: principal.clone(),
    };
    let mut binding = match &lease.port {
        Some(port) => Some(resolve(port, &principal, 1, &req.target_ref, kind).await?),
        None => None,
    };
    let (page, linked_chats_allowed) =
        startup::page_call(kind, lease.port.as_ref(), !owner.remote())?;
    let items = startup::history(kind, lease.port.as_ref(), binding.as_mut()).await?;
    let mut features = binding
        .as_ref()
        .map_or_else(inactive, |b| b.features.clone());
    let (stop, stop_rx) = watch::channel(false);
    let mut media = Media::default();
    let answer = media
        .open(
            service.clone(),
            &req,
            &session,
            &features,
            items,
            stop_rx.clone(),
        )
        .await?;
    if kind == Transport::CodexWebrtc && media.bridge.is_none() {
        features.can_type = false;
    }
    let (attach, rx) = mpsc::channel(1);
    let window = *lock(&manager.attach_timeout);
    let expires = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .saturating_add(window);
    let started = LiveV2Started {
        session_id: session.clone(),
        epoch: principal.epoch.clone(),
        scope_revision: 1,
        accepted_features: features.clone(),
        media: answer,
        expires_at: expires.as_millis() as u64,
        linked_chats_allowed,
    };
    let recorder = Arc::new(Mutex::new(Recorder::new(
        session.clone(),
        principal.epoch.clone(),
    )));
    let mut call = Call {
        target: Arc::new(Mutex::new(req.target_ref.as_str().to_owned())),
        recorder,
        principal,
        kind,
        media,
        binding,
        features,
        port: lease.port.clone(),
        revision: 1,
        actions: JoinSet::new(),
        calls: HashSet::new(),
        seen: HashSet::new(),
        pending: HashMap::new(),
        switching: false,
        wire: None,
        end: Arc::default(),
        detached: Arc::default(),
        policy: *lock(&manager.detach),
        resumable: false,
        degraded: false,
        turns: turns::TurnCards::new(startup::text(&req.locale)),
    };
    {
        let mut entries = lock(&manager.v2.entries);
        if service.is_shutting_down() || manager.slots.is_closed() {
            return Err(Code::HostOffline);
        }
        entries.insert(
            session.as_str().to_owned(),
            Entry {
                owner,
                target: call.target.clone(),
                attach,
                outlives_socket: outlives_socket(kind),
                claimed: false,
                resumable: false,
                detached: call.detached.clone(),
                end: call.end.clone(),
                stop: stop.clone(),
            },
        );
    }
    tokio::spawn(async move {
        let reason = (call.drive(rx, window, cancel, Some(stop_rx.clone()), page)).await;
        lock(&manager.v2.entries).remove(session.as_str());
        stop.send_replace(true);
        // Invalidate queued output before waiting for any task to unwind.
        lock(&call.recorder).close(reason);
        call.binding.take();
        call.actions.abort_all();
        drop(audio_lock);
        let disconnect = async {
            if let Some(port) = lease.port.take() {
                let _ = timeout(RPC_TIMEOUT, port.disconnect(&lease.principal)).await;
            }
        };
        let finish = async {
            if let Some(wire) = call.wire.take() {
                wire.finish().await;
            }
        };
        tokio::join!(biased; disconnect, finish, call.media.shutdown(), call.actions.shutdown());
        drop(permit);
        drop(stop_rx);
    });
    Ok(started)
}

pub(super) type Timeline = Arc<Mutex<Recorder>>;
enum Action {
    Rebind(Binding),
    Work(LiveV2Work),
    Typed(Id, String),
    Saved,
}
struct Completion {
    revision: u32,
    tool: Option<Id>,
    result: LiveResult<Action>,
}
struct Call {
    /// The chat the call is on now, shared with its [Entry].
    target: Arc<Mutex<String>>,
    recorder: Timeline,
    principal: LivePrincipal,
    kind: Transport,
    media: Media,
    binding: Option<Binding>,
    features: LiveV2Features,
    port: Option<Port>,
    revision: u32,
    actions: JoinSet<Completion>,
    calls: HashSet<Id>,
    seen: HashSet<[u8; 32]>,
    pending: HashMap<Id, tokio::task::AbortHandle>,
    switching: bool,
    wire: Option<Wire>,
    /// The person ended the call without its socket.
    end: Arc<Notify>,
    detached: Arc<AtomicBool>,
    policy: DetachPolicy,
    /// The attached page comes back after a loss, and the media does not need its socket.
    resumable: bool,
    /// The provider's event side is gone while the media goes on.
    degraded: bool,
    turns: turns::TurnCards,
}

async fn observation(binding: &mut Option<Binding>) -> Option<LiveUpdate> {
    match binding.as_mut().and_then(|b| b.subscription.as_mut()) {
        Some(sub) => sub.recv().await,
        None => std::future::pending().await,
    }
}

impl Call {
    async fn drive(
        &mut self,
        mut attach: mpsc::Receiver<Attachment>,
        window: Duration,
        mut revoke: Cancel,
        mut shutdown: Cancel,
        mut page: Cancel,
    ) -> Code {
        let deadline = tokio::time::sleep(window);
        tokio::pin!(deadline);
        let mut ws_revoke = None;
        let end = self.end.clone();
        loop {
            // Rotate media, actions and controls fairly, while revocation always wins.
            if [&revoke, &ws_revoke]
                .into_iter()
                .flatten()
                .any(|r: &watch::Receiver<bool>| *r.borrow() || r.has_changed().is_err())
            {
                return Code::Revoked;
            }
            let outcome = tokio::select! {
                _ = cancelled(&mut revoke) => return Code::Revoked,
                _ = cancelled(&mut ws_revoke) => return Code::Revoked,
                _ = cancelled(&mut shutdown) => return Code::HostOffline,
                _ = cancelled(&mut page) => return Code::NotAllowed,
                () = end.notified() => return Code::UserEnd,
                // The registry admits a second socket only for a page that comes back.
                Some(a) = attach.recv() => {
                    ws_revoke = a.cancel;
                    if ws_revoke.as_ref().is_some_and(|v| *v.borrow() || v.has_changed().is_err()) {
                        return Code::Revoked;
                    }
                    self.detached.store(false, Ordering::Release);
                    self.resumable = a.caps.reattach && outlives_socket(self.kind);
                    self.wire = Some(Wire::attach(
                        a.socket,
                        self.recorder.clone(),
                        a.caps,
                        self.policy,
                    ));
                    Ok(())
                }
                _ = &mut deadline, if self.wire.is_none() => return Code::Disconnected,
                update = observation(&mut self.binding) => {
                    match update {
                        None => return Code::Revoked,
                        Some(LiveUpdate::Resync) => return Code::ScopeChanged,
                        Some(LiveUpdate::Work(w)) => lock(&self.recorder).work(w),
                        Some(LiveUpdate::Notice(n)) => lock(&self.recorder).notice(n),
                    }
                    Ok(())
                }
                input = client(&mut self.wire) => {
                    let msg = match input {
                        Input::Message(msg) => Some(msg),
                        Input::Lost if self.resumable => {
                            // The media goes on without the socket. Its grant watch goes with it, and the
                            // one of the start request stays. The microphone stays claimed too, because
                            // the page may still be capturing.
                            self.wire = None;
                            ws_revoke = None;
                            self.detached.store(true, Ordering::Release);
                            deadline
                                .as_mut()
                                .reset(tokio::time::Instant::now() + self.policy.hold);
                            continue;
                        }
                        Input::Closed | Input::Lost | Input::Broken => None,
                    };
                    // Never splice PCM around a dropped chunk. It could contain
                    // the only silence boundary separating two utterances.
                    let pcm = matches!(msg, Some(Message::Binary(_)));
                    match self.message(msg) {
                        Err(Code::Overloaded) if pcm => return Code::Overloaded,
                        Err(Code::ScopeChanged)
                            if matches!(self.kind, Transport::GeminiPcm | Transport::XaiPcm)
                                && self.switching =>
                        {
                            return Code::ScopeChanged;
                        }
                        result => result,
                    }
                },
                ready = self.actions.join_next(), if !self.actions.is_empty() => match ready {
                    Some(Ok(done)) => self.complete(done),
                    Some(Err(err)) if err.is_cancelled() => Ok(()),
                    _ => return Code::ProviderError,
                },
                event = receive(&mut self.media.codex) => self.codex(event),
                event = receive(&mut self.media.gemini) => match event {
                    Some(event) => self.gemini(event),
                    None => {
                        self.media.gemini = None;
                        Ok(())
                    }
                },
                event = receive(&mut self.media.local) => {
                    match event {
                        Some(LocalEvent::Speech(active)) => lock(&self.recorder).speech(active),
                        Some(LocalEvent::Caption { item, op, text }) => {
                            lock(&self.recorder).caption(Role::User, Some(&item), None, op, &text, None);
                        }
                        None => self.media.local = None,
                    }
                    Ok(())
                }
                result = self.media.workers.join_next(), if !self.media.workers.is_empty() => {
                    return result.and_then(Result::ok).and_then(Result::err).unwrap_or(Code::Disconnected);
                }
            };
            if let Err(code) = outcome {
                // Typing needs the provider's event side. Without it the call still talks.
                let survives = self.degraded && code == Code::ProviderError;
                if !survives
                    && matches!(
                        code,
                        Code::UserEnd
                            | Code::Revoked
                            | Code::Disconnected
                            | Code::HostOffline
                            | Code::ProviderError
                            | Code::Limit
                    )
                {
                    return code;
                }
                lock(&self.recorder).error(code);
            }
        }
    }

    fn codex(&mut self, event: Option<RealtimeNotification>) -> LiveResult<()> {
        use RealtimeNotification as N;
        let (role, item, op, text) = match event {
            Some(N::TranscriptDelta { role, delta, .. }) => (role, None, Op::Append, delta),
            Some(N::TranscriptDone { role, text, .. }) => (role, None, Op::Final, text),
            Some(N::ItemTranscript {
                role,
                item_id,
                text,
                done,
                ..
            }) => (
                role,
                Some(item_id),
                if done { Op::Final } else { Op::Append },
                text,
            ),
            // After SDP negotiation a sideband failure can leave media flowing.
            // Record it even before attachment. Closed or stream loss ends the call.
            Some(N::Error { message, .. }) => {
                self.degraded |= is_sideband_unavailable(&message);
                tracing::warn!(
                    degraded = self.degraded,
                    "Live v2 received a realtime provider warning"
                );
                lock(&self.recorder).error(Code::ProviderError);
                return Ok(());
            }
            Some(N::Turn { turn_id, state, .. }) => return self.turn(&turn_id, state),
            // The end of a sideband that never connected says nothing about the media. The stream itself
            // still ends with the provider process, and that ends the call.
            Some(N::Closed {
                reason: Some(reason),
                ..
            }) if self.degraded && reason != "requested" => return Ok(()),
            None | Some(N::Closed { .. }) => return Err(Code::Disconnected),
            Some(N::Started { .. } | N::Sdp { .. } | N::OutputAudioDelta { .. }) => return Ok(()),
        };
        let role = match role.as_str() {
            "user" => Role::User,
            "assistant" => Role::Assistant,
            _ => return Ok(()),
        };
        lock(&self.recorder).caption(role, item.as_deref(), None, op, &text, None);
        Ok(())
    }

    fn gemini(&mut self, event: gemini::Event) -> LiveResult<()> {
        use gemini::Event as E;
        match event {
            E::Audio { response, pcm } => {
                let generation = lock(&self.recorder).audio(&response);
                if let (Some(g), Some(w)) = (generation, &self.wire) {
                    w.audio.try_send((g, pcm)).map_err(|_| Code::Overloaded)?;
                }
            }
            E::Caption {
                role,
                item,
                response,
                op,
                text,
            } => lock(&self.recorder).caption(
                role,
                Some(&item),
                response.as_deref(),
                op,
                &text,
                None,
            ),
            E::Interrupted => {
                lock(&self.recorder).interrupt(None);
            }
            E::TurnComplete => lock(&self.recorder).end_output(),
            E::Tool { call_id, goal } => {
                let target = self
                    .binding
                    .as_ref()
                    .map(|b| b.scope.selected.clone())
                    .ok_or(Code::NotAllowed)?;
                self.tool(call_id, target, goal)?;
            }
            E::Cancel(call) => {
                if let Some(handle) = self.pending.remove(&call) {
                    handle.abort();
                }
            }
        }
        Ok(())
    }

    fn message(&mut self, msg: Option<Message>) -> LiveResult<()> {
        match msg {
            None | Some(Message::Close(_)) => Err(Code::Disconnected),
            Some(Message::Binary(bytes)) => {
                if bytes.is_empty() || bytes.len() % 2 != 0 {
                    return Err(Code::InvalidFrame);
                }
                self.media
                    .pcm
                    .as_ref()
                    .ok_or(Code::InvalidFrame)?
                    .try_send(bytes.to_vec())
                    .map_err(|_| Code::Overloaded)
            }
            Some(Message::Text(json)) => self.control(Control::decode(json.as_bytes())?),
            _ => Ok(()),
        }
    }

    fn control(&mut self, frame: Control) -> LiveResult<()> {
        macro_rules! envelope {
            ($($kind:ident),*) => { match &frame {
                $(Control::$kind { session_id, epoch, scope_revision, client_event_id, .. })|*
                    => (session_id,epoch,*scope_revision,client_event_id)
            }}
        }
        let (session, epoch, revision, event) = envelope!(
            TypedInput,
            SaveSummary,
            Interrupt,
            SelectScope,
            Propose,
            Decide,
            CancelJob,
            Playback,
            Resync,
            Stop,
            ProviderEvent
        );
        if session != &self.principal.session || epoch != &self.principal.epoch {
            return Err(Code::NotAllowed);
        }
        if matches!(frame, Control::Stop { .. }) {
            return Err(Code::UserEnd);
        }
        if revision != self.revision {
            return Err(Code::ScopeChanged);
        }
        if self.seen.len() >= MAX_EVENTS {
            return Err(Code::Limit);
        }
        if event.as_str().starts_with("tool:") {
            return Err(Code::InvalidFrame);
        }
        if !self.seen.insert(Sha256::digest(event.as_str()).into()) {
            return Ok(());
        }
        match frame {
            Control::Resync { .. } => {
                if let Some(w) = &self.wire {
                    let _ = w.resync.try_send(());
                }
                Ok(())
            }
            Control::Interrupt { args, .. } => {
                if !lock(&self.recorder).interrupt(Some(&args.output_generation)) {
                    return Err(Code::InvalidFrame);
                }
                Ok(())
            }
            Control::Playback { args, .. } if self.features.playback_feedback => {
                lock(&self.recorder).playback(args);
                Ok(())
            }
            Control::ProviderEvent {
                args,
                client_event_id,
                ..
            } if self.kind == Transport::OpenaiWebrtc => self.provider(args, client_event_id),
            Control::SelectScope { args, .. } => self.select_scope(args.target_ref),
            Control::Propose {
                args,
                client_event_id,
                ..
            } => self.action(
                client_event_id,
                None,
                Request::Propose(args.target_ref, args.goal),
            ),
            Control::Decide {
                args,
                client_event_id,
                ..
            } => self.action(
                client_event_id,
                None,
                Request::Decide(
                    args.request_id,
                    if args.approve {
                        LiveDecision::Approve(args.approval_digest)
                    } else {
                        LiveDecision::Decline
                    },
                ),
            ),
            Control::CancelJob {
                args,
                client_event_id,
                ..
            } => self.action(client_event_id, None, Request::Cancel(args.job_id)),
            Control::SaveSummary {
                args,
                client_event_id,
                ..
            } => self.action(
                client_event_id,
                None,
                Request::Save(args.target_ref, args.summary),
            ),
            Control::TypedInput {
                args,
                client_event_id,
                ..
            } => self.action(client_event_id, None, Request::Type(args.text)),
            _ => Err(Code::NotAllowed),
        }
    }

    fn provider(&mut self, event: ProviderEvent, echo: Id) -> LiveResult<()> {
        let (item, response, role, op, text) = match event {
            ProviderEvent::Delta {
                item_id,
                response_id,
                role,
                delta,
            } => (item_id, response_id, role, Op::Append, delta),
            ProviderEvent::Final {
                item_id,
                response_id,
                role,
                text,
            } => (item_id, response_id, role, Op::Final, text),
            ProviderEvent::SpeechStart { item_id } => {
                let mut rec = lock(&self.recorder);
                rec.interrupt_streaming();
                rec.speech(true);
                rec.caption(
                    Role::User,
                    Some(item_id.as_str()),
                    None,
                    Op::Replace,
                    "",
                    Some(echo),
                );
                return Ok(());
            }
            ProviderEvent::SpeechEnd { .. } => {
                lock(&self.recorder).speech(false);
                return Ok(());
            }
            ProviderEvent::ToolProposal {
                call_id,
                target_ref,
                goal,
            } => return self.tool(call_id, target_ref, goal),
        };
        if role == Role::Assistant && response.is_none() {
            return Err(Code::InvalidFrame);
        }
        lock(&self.recorder).caption(
            role,
            Some(item.as_str()),
            response.as_ref().map(Id::as_str),
            op,
            text.as_str(),
            Some(echo),
        );
        Ok(())
    }

    // Read paths travel verbatim in goal through the same proposal as other
    // work. Only the port decides if a read is allowed or requires consent.
    // PR1 only accepts fully assembled data-channel proposals. Provider IDs
    // never share the client's event-id namespace or authorize a decision.
    fn tool(&mut self, call: Id, target: Id, goal: LiveV2Input) -> LiveResult<()> {
        if self.calls.contains(&call) {
            return Ok(());
        }
        if self.calls.len() >= MAX_CALLS {
            return Err(Code::Limit);
        }
        self.calls.insert(call.clone());
        let event = id(format!("tool:{:x}", Sha256::digest(call.as_str())))?;
        let result = self.action(event, Some(call.clone()), Request::Propose(target, goal));
        if result.is_err() {
            self.tool_reply(&call, false)?;
        }
        result
    }
    fn tool_reply(&self, call: &Id, accepted: bool) -> LiveResult<()> {
        if let Some(tx) = &self.media.commands {
            tx.try_send(gemini::Command::ToolResult {
                call_id: call.as_str().to_owned(),
                accepted,
            })
            .map_err(|_| Code::ProviderError)?;
        }
        Ok(())
    }

    fn select_scope(&mut self, target: Id) -> LiveResult<()> {
        target_kind(&target)?;
        let port = self.port.clone().ok_or(Code::NotAllowed)?;
        if self.switching {
            return Err(Code::ScopeChanged);
        }
        let principal = self.principal.clone();
        let kind = self.kind;
        let revision = self.revision.checked_add(1).ok_or(Code::Limit)?;
        self.switching = true;
        self.actions.abort_all();
        self.pending.clear();
        self.binding.take();
        // Gemini and Grok function calls carry no scope revision. Never rebind a live
        // provider stream. A changed target needs a fresh, explicit start.
        if matches!(kind, Transport::GeminiPcm | Transport::XaiPcm) {
            return Err(Code::ScopeChanged);
        }
        self.actions.spawn(async move {
            let result = timeout(
                RPC_TIMEOUT,
                resolve(&port, &principal, revision, &target, kind),
            )
            .await
            .unwrap_or(Err(Code::Revoked))
            .map(Action::Rebind);
            Completion {
                revision,
                tool: None,
                result,
            }
        });
        Ok(())
    }

    fn action(&mut self, event: Id, tool: Option<Id>, request: Request) -> LiveResult<()> {
        if self.switching {
            return Err(Code::ScopeChanged);
        }
        if self.actions.len() >= MAX_ACTIONS {
            return Err(Code::Overloaded);
        }
        let port = self.port.clone().ok_or(Code::NotAllowed)?;
        let binding = self.binding.as_ref().ok_or(Code::NotAllowed)?;
        let scope = binding.scope.clone();
        let permission = request.check(&scope, &self.features)?;
        let revision = self.revision;
        let key = tool.clone();
        let handle = self.actions.spawn(async move {
            let result = async {
                port.authorize(&scope, permission).await?;
                if permission == LivePermission::Read {
                    port.authorize(&scope, LivePermission::Propose).await?;
                }
                match request {
                    Request::Propose(_, goal) => {
                        port.propose(&scope, &event, &goal).await.map(Action::Work)
                    }
                    Request::Decide(req, decision) => port
                        .decide(&scope, &event, &req, decision)
                        .await
                        .map(Action::Work),
                    Request::Cancel(job) => {
                        port.cancel(&scope, &event, &job).await.map(Action::Work)
                    }
                    Request::Save(_, summary) => port
                        .save_summary(&scope, &event, &summary)
                        .await
                        .map(|_| Action::Saved),
                    Request::Type(input) => Ok(Action::Typed(event, input.as_str().to_owned())),
                }
            }
            .await;
            Completion {
                revision,
                tool,
                result,
            }
        });
        if let Some(call) = key {
            self.pending.insert(call, handle);
        }
        Ok(())
    }

    fn complete(&mut self, done: Completion) -> LiveResult<()> {
        if self.switching {
            if done.revision <= self.revision {
                return Ok(());
            }
            let Ok(Action::Rebind(binding)) = done.result else {
                return Err(Code::Revoked);
            };
            if binding.features != self.features {
                return Err(Code::Revoked);
            }
            *lock(&self.target) = binding.scope.selected.as_str().to_owned();
            self.binding = Some(binding);
            self.revision = done.revision;
            self.switching = false;
            lock(&self.recorder).change_scope(self.revision);
            return Ok(());
        }
        if self.revision != done.revision {
            return Ok(());
        }
        if let Some(call) = done.tool {
            if self.pending.remove(&call).is_none() {
                return Ok(());
            }
            // A proposal or approval prompt is not an acceptance receipt.
            use goat2_contracts::LiveV2WorkState as State;
            let accepted = matches!(&done.result, Ok(Action::Work(work))
                if matches!(work.state, State::Accepted | State::Running | State::NeedsInput | State::Succeeded));
            self.tool_reply(&call, accepted)?;
        }
        match done.result? {
            Action::Work(work) => lock(&self.recorder).work(work),
            Action::Saved => {}
            Action::Typed(event, text) => {
                if let Some(bridge) = self.media.bridge.clone() {
                    let revision = self.revision;
                    self.actions.spawn(async move {
                        let result = match timeout(
                            super::APPEND_CONTEXT_TIMEOUT,
                            bridge.append_text(ConversationTextRole::User, text),
                        )
                        .await
                        {
                            Ok(Ok(_)) => Ok(Action::Saved),
                            _ => Err(Code::ProviderError),
                        };
                        Completion {
                            revision,
                            tool: None,
                            result,
                        }
                    });
                } else if let Some(tx) = &self.media.commands {
                    tx.try_send(gemini::Command::Typed(text.clone()))
                        .map_err(|_| Code::Overloaded)?;
                    lock(&self.recorder).caption(
                        Role::User,
                        Some(unique()?.as_str()),
                        None,
                        Op::Final,
                        &text,
                        Some(event),
                    );
                } else {
                    return Err(Code::NotAllowed);
                }
            }
            Action::Rebind(_) => return Err(Code::ScopeChanged),
        }
        Ok(())
    }
}
enum Request {
    Propose(Id, LiveV2Input),
    Decide(Id, LiveDecision),
    Cancel(Id),
    Save(Id, LiveV2Input),
    Type(LiveV2Input),
}
impl Request {
    fn check(&self, scope: &LiveScope, features: &LiveV2Features) -> LiveResult<LivePermission> {
        let work = features.work_scopes.contains(&scope.kind);
        match self {
            Self::Propose(target, _) if work && *target == scope.selected => {
                Ok(LivePermission::Propose)
            }
            // Thread exploration uses the same envelope as dispatch. The
            // bridge admits only explicit projections for read-only scopes.
            Self::Propose(target, _)
                if *target == scope.selected
                    && features.observations.contains(&LiveV2Observation::Thread) =>
            {
                Ok(LivePermission::Read)
            }
            Self::Decide(..) if work => Ok(LivePermission::Decide),
            Self::Cancel(_) if work => Ok(LivePermission::Cancel),
            Self::Save(target, _) if features.can_save_summary && *target == scope.selected => {
                Ok(LivePermission::SaveSummary)
            }
            Self::Type(_) if features.can_type => Ok(LivePermission::Type),
            _ => Err(Code::NotAllowed),
        }
    }
}

#[cfg(test)]
#[path = "v2_tests.rs"]
mod v2_tests;
