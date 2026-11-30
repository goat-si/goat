//! The host side of the desktop tab relay (P3-S slice 2a; frames in
//! [goat2_contracts::screen_relay]).
//!
//! The host mints a relay credential at start and writes it only to host.json. Electron main
//! reads it there and attaches over its own WebSocket ([goat2_contracts::ClientFrame::DesktopScreenAttach]).
//! One attachment per host: a newer one replaces the older. Screen cells reach the desktop's
//! tabs through [TabPort].
//!
//! When a request counts as sent: the connection's socket writer asks the request's [WriteGate]
//! right before writing it. The gate, the deadline and a replacement decide under one lock: a
//! request whose deadline passed, or whose attachment was replaced, before its gate admitted it
//! was never written and ends [TabSend::NotSent]; once admitted it may have landed, and without
//! an answer it ends [TabSend::NoAnswer] (never replayed).
//!
//! Every relay frame is live only: nothing here logs a frame, a url, a value or the credential.
use async_trait::async_trait;
use goat2_contracts::ThreadId;
use goat2_contracts::screen_relay::{
    SCREEN_RELAY_VERSION, ScreenRelayEpoch, ScreenRelayRequestId, ScreenRelayThreadKey,
    ScreenTabEventKind, ScreenTabOutcome, ScreenTabRef, ScreenTabRefusalReason, ScreenTabRequest,
    ScreenTabReset,
};
use goat2_contracts::subscribe::HostFrame;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use tokio::sync::oneshot;
use tokio::time::Instant;

/// Tabs the relay remembers (closed ones, and the newest generation of each), oldest
/// forgotten first; a forgotten one is still checked by the desktop itself.
const TABS_KEPT: usize = 4096;
/// Request sequence numbers stay within 15 digits (P3-B's port id pattern).
const SEQ_MAX: u64 = 999_999_999_999_999;

/// How a relayed tab request ended, as the cell dispatcher needs it.
#[derive(Debug)]
pub enum TabSend {
    /// No desktop relay is attached, or this host does not know its machine id yet: nothing was
    /// sent.
    Unavailable,
    /// Queued but never written: the deadline passed or the attachment was replaced or closed
    /// first. Nothing was sent.
    NotSent,
    /// The desktop answered (or the host refused before sending, as refused).
    Answered(ScreenTabOutcome),
    /// Written, but no answer came in time (deadline, the attachment was replaced or closed):
    /// possibly landed, never replayed.
    NoAnswer,
}

/// What screen cells use to reach a thread's desktop tabs.
#[async_trait]
pub trait TabPort: Send + Sync {
    /// Whether the relay takes desktops at all (the GOAT2_SCREEN_RELAY switch).
    fn enabled(&self) -> bool {
        true
    }
    /// The scoped thread key ("<environmentId>:<threadId>") this host uses for the thread.
    fn thread_key(&self, thread: &ThreadId) -> Option<ScreenRelayThreadKey>;
    /// Send one request for the thread's tabs and wait for its answer until deadline.
    async fn send(
        &self,
        thread: &ThreadId,
        request: ScreenTabRequest,
        deadline: Instant,
    ) -> TabSend;
}

/// Why an attach was refused. Each is answered as a command_result error with this reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachRefusal {
    /// The relay switch is off (GOAT2_SCREEN_RELAY): no desktop may attach yet.
    Disabled,
    NotAuthorized,
    VersionUnsupported,
}

impl AttachRefusal {
    pub fn reason(self) -> &'static str {
        match self {
            Self::Disabled => "not_available",
            Self::NotAuthorized => "not_authorized",
            Self::VersionUnsupported => "version_unsupported",
        }
    }
}

/// Queues a request frame for the attached connection with the gate its writer must pass;
/// false when that connection is gone (nothing queued).
pub type RelaySink = Arc<dyn Fn(HostFrame, WriteGate) -> bool + Send + Sync>;

/// Asked by the socket writer right before it writes a request frame: true (and from then on
/// the request may have landed) only while the request is still pending on the same
/// attachment and its deadline has not passed.
pub struct WriteGate {
    state: Weak<Mutex<State>>,
    seq: u64,
    id: String,
}

impl std::fmt::Debug for WriteGate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WriteGate")
    }
}

impl WriteGate {
    pub fn admit(self) -> bool {
        let Some(state) = self.state.upgrade() else {
            return false;
        };
        let mut state = state.lock().unwrap();
        let Some(pending) = state
            .current
            .as_mut()
            .filter(|a| a.seq == self.seq)
            .and_then(|a| a.pending.get_mut(&self.id))
        else {
            return false;
        };
        if Instant::now() >= pending.deadline {
            return false;
        }
        pending.written = true;
        true
    }
}

enum Answer {
    Outcome(ScreenTabOutcome),
    NotSent,
}

struct Pending {
    answer: oneshot::Sender<Answer>,
    deadline: Instant,
    written: bool,
}

struct Attachment {
    seq: u64,
    epoch: ScreenRelayEpoch,
    next_request: u64,
    sink: RelaySink,
    pending: HashMap<String, Pending>,
}

impl Drop for Attachment {
    /// Replaced or closed: a request never written ends NotSent; a written one ends without an
    /// answer (its sender is dropped).
    fn drop(&mut self) {
        for (_, pending) in self.pending.drain() {
            if !pending.written {
                let _ = pending.answer.send(Answer::NotSent);
            }
        }
    }
}

type TabKey = (String, String);

#[derive(Default)]
struct State {
    attach_count: u64,
    current: Option<Attachment>,
    /// Per (thread key, tab id): the newest generation an event or answer showed, and whether
    /// that generation is closed.
    tabs: HashMap<TabKey, (u64, bool)>,
    tab_order: VecDeque<TabKey>,
}

impl State {
    fn learn(&mut self, tab: &ScreenTabRef, closed: bool) {
        let key = tab_key(tab);
        match self.tabs.get_mut(&key) {
            Some((generation, was_closed)) => {
                if tab.generation > *generation {
                    *generation = tab.generation;
                    *was_closed = closed;
                } else if tab.generation == *generation {
                    *was_closed |= closed;
                }
            }
            None => {
                self.tabs.insert(key.clone(), (tab.generation, closed));
                self.tab_order.push_back(key);
                while self.tab_order.len() > TABS_KEPT {
                    if let Some(old) = self.tab_order.pop_front() {
                        self.tabs.remove(&old);
                    }
                }
            }
        }
    }

    /// A refusal the host can give before sending: an older generation than one already seen,
    /// or a closed tab.
    fn refusal(&self, tab: &ScreenTabRef) -> Option<ScreenTabRefusalReason> {
        let (generation, closed) = self.tabs.get(&tab_key(tab))?;
        if tab.generation < *generation {
            Some(ScreenTabRefusalReason::StaleGeneration)
        } else if tab.generation == *generation && *closed {
            Some(ScreenTabRefusalReason::TabClosed)
        } else {
            None
        }
    }
}

pub struct TabRelay {
    credential: String,
    /// Off until the desktop side enforces each request's deadline (round 2 P1 on 05a7a2cd:
    /// a frame already on the socket can reach the desktop after the cell gave up). On only
    /// with GOAT2_SCREEN_RELAY=1.
    enabled: bool,
    environment: OnceLock<String>,
    state: Arc<Mutex<State>>,
}

impl std::fmt::Debug for TabRelay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TabRelay(<credential redacted>)")
    }
}

/// 32 random bytes as base64url without padding (43 characters).
pub fn new_credential() -> String {
    use base64::Engine as _;
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn tab_key(tab: &ScreenTabRef) -> TabKey {
    (
        tab.thread_id.as_str().to_owned(),
        tab.tab_id.as_str().to_owned(),
    )
}

fn request_tab(request: &ScreenTabRequest) -> Option<&ScreenTabRef> {
    match request {
        ScreenTabRequest::Close { tab_ref }
        | ScreenTabRequest::Navigate { tab_ref, .. }
        | ScreenTabRequest::History { tab_ref, .. }
        | ScreenTabRequest::Observe { tab_ref, .. }
        | ScreenTabRequest::Logs { tab_ref, .. } => Some(tab_ref),
        _ => None,
    }
}

/// Removes a request still pending when its waiter goes away (a stopped cell drops the wait);
/// a request never written then is never written.
struct PendingGuard<'a> {
    state: &'a Mutex<State>,
    seq: u64,
    id: String,
}

impl PendingGuard<'_> {
    /// Takes the request off the attachment; whether it had been written.
    fn take(&self) -> Option<bool> {
        let mut state = self.state.lock().unwrap();
        let current = state.current.as_mut().filter(|a| a.seq == self.seq)?;
        current.pending.remove(&self.id).map(|p| p.written)
    }
}

impl Drop for PendingGuard<'_> {
    fn drop(&mut self) {
        self.take();
    }
}

impl TabRelay {
    /// The host's relay: on only when GOAT2_SCREEN_RELAY=1.
    pub fn new() -> Self {
        let mut relay = Self::with_credential(new_credential());
        relay.enabled = std::env::var("GOAT2_SCREEN_RELAY").is_ok_and(|v| v == "1");
        relay
    }

    /// A relay that takes attachments (tests, and the switch on).
    pub fn with_credential(credential: String) -> Self {
        Self {
            credential,
            enabled: true,
            environment: OnceLock::new(),
            state: Arc::default(),
        }
    }

    /// Turns attaching off (the switch, and its tests).
    pub fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }

    /// The credential, for host.json only.
    pub fn credential_for_host_json(&self) -> &str {
        &self.credential
    }

    /// This machine's environment id (its device id), once known.
    pub fn set_environment(&self, environment: String) {
        let _ = self.environment.set(environment);
    }

    /// Checks an attach frame as it arrived, before it is parsed: the credential first (a
    /// missing, malformed or wrong one is not_authorized, so nothing else is told to a caller
    /// without it), then the version (anything but 1 is version_unsupported).
    pub fn check_attach(&self, frame: &serde_json::Value) -> Result<(), AttachRefusal> {
        if !self.enabled {
            return Err(AttachRefusal::Disabled);
        }
        let authorized = frame
            .get("relayCredential")
            .and_then(serde_json::Value::as_str)
            .and_then(goat2_contracts::screen_relay::ScreenRelayCredential::new)
            .is_some_and(|c| c.verify(&self.credential));
        if !authorized {
            return Err(AttachRefusal::NotAuthorized);
        }
        if frame.get("version").and_then(serde_json::Value::as_u64)
            != Some(u64::from(SCREEN_RELAY_VERSION))
        {
            return Err(AttachRefusal::VersionUnsupported);
        }
        Ok(())
    }

    /// Makes this connection the attached relay (after [Self::check_attach] and a full parse);
    /// an older attachment is replaced (see [Attachment]'s drop). Returns this attachment's
    /// number, which the connection passes back with replies, events and its detach.
    pub fn attach(&self, epoch: ScreenRelayEpoch, sink: RelaySink) -> u64 {
        let old = {
            let mut state = self.state.lock().unwrap();
            state.attach_count += 1;
            let seq = state.attach_count;
            let old = state.current.replace(Attachment {
                seq,
                epoch,
                next_request: 0,
                sink,
                pending: HashMap::new(),
            });
            (old, seq)
        };
        let (old, seq) = old;
        drop(old);
        seq
    }

    /// The connection with this attachment closed.
    pub fn detach(&self, seq: u64) {
        let old = {
            let mut state = self.state.lock().unwrap();
            if state.current.as_ref().is_some_and(|a| a.seq == seq) {
                state.current.take()
            } else {
                None
            }
        };
        drop(old);
    }

    pub fn is_attached(&self) -> bool {
        self.state.lock().unwrap().current.is_some()
    }

    /// An answer from the connection with attachment seq. An answer from another connection, for
    /// an id never written or already settled, or after the request's deadline is dropped.
    /// Returns whether it was taken.
    pub fn reply(&self, seq: u64, id: &ScreenRelayRequestId, outcome: ScreenTabOutcome) -> bool {
        let mut state = self.state.lock().unwrap();
        let Some(current) = state.current.as_mut().filter(|a| a.seq == seq) else {
            return false;
        };
        match current.pending.get(id.as_str()) {
            Some(p) if p.written && Instant::now() < p.deadline => {}
            _ => return false,
        }
        let Some(pending) = current.pending.remove(id.as_str()) else {
            return false;
        };
        // A receipt for another request id cannot vouch for this one: treat the answer as
        // unknown (possibly landed).
        let receipt = match &outcome {
            ScreenTabOutcome::Ok { receipt, .. } | ScreenTabOutcome::Refused { receipt, .. } => {
                receipt.as_ref()
            }
            _ => None,
        };
        let outcome = if receipt.is_some_and(|r| r.request_id != *id) {
            ScreenTabOutcome::Unknown {
                reason: goat2_contracts::screen_relay::ScreenTabUnknownReason::NotInLedger,
            }
        } else {
            outcome
        };
        pending.answer.send(Answer::Outcome(outcome)).is_ok()
    }

    /// A tab event from the connection with attachment seq. An event whose tab is not the
    /// named thread's is dropped; otherwise the relay learns the tab's newest generation and
    /// whether it closed, so later requests for an older or closed one are refused before
    /// anything is sent.
    pub fn event(
        &self,
        seq: u64,
        thread_key: &ScreenRelayThreadKey,
        tab_ref: &ScreenTabRef,
        kind: &ScreenTabEventKind,
        reset: Option<&ScreenTabReset>,
    ) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.current.as_ref().is_none_or(|a| a.seq != seq)
            || tab_ref.thread_id.as_str() != thread_key.as_str()
        {
            return false;
        }
        if matches!(kind, ScreenTabEventKind::State) {
            state.learn(tab_ref, matches!(reset, Some(ScreenTabReset::Closed)));
        }
        true
    }
}

impl Default for TabRelay {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl TabPort for TabRelay {
    fn enabled(&self) -> bool {
        self.enabled
    }

    fn thread_key(&self, thread: &ThreadId) -> Option<ScreenRelayThreadKey> {
        let environment = self.environment.get()?;
        ScreenRelayThreadKey::new(format!("{environment}:{}", thread.as_str()))
    }

    async fn send(
        &self,
        thread: &ThreadId,
        request: ScreenTabRequest,
        deadline: Instant,
    ) -> TabSend {
        let Some(thread_key) = self.thread_key(thread) else {
            return TabSend::Unavailable;
        };
        let refused = |reason| {
            TabSend::Answered(ScreenTabOutcome::Refused {
                reason,
                receipt: None,
            })
        };
        // A tab of another thread never leaves the host.
        let tab = request_tab(&request).cloned();
        if tab
            .as_ref()
            .is_some_and(|t| t.thread_id.as_str() != thread_key.as_str())
        {
            return refused(ScreenTabRefusalReason::NotOwner);
        }
        let closes = matches!(request, ScreenTabRequest::Close { .. });
        let (answer, guard) = {
            let mut state = self.state.lock().unwrap();
            // Checked under the lock that admits the send: an event that lands meanwhile is
            // seen either here or not at all before this request is queued.
            if let Some(reason) = tab.as_ref().and_then(|t| state.refusal(t)) {
                return refused(reason);
            }
            if Instant::now() >= deadline {
                return TabSend::NotSent;
            }
            let Some(current) = state.current.as_mut() else {
                return TabSend::Unavailable;
            };
            if current.next_request >= SEQ_MAX {
                return TabSend::Unavailable;
            }
            current.next_request += 1;
            let Some(id) = ScreenRelayRequestId::new(format!(
                "{}.host{}:{}",
                current.epoch.as_str(),
                current.seq,
                current.next_request
            )) else {
                return TabSend::Unavailable;
            };
            let (tx, rx) = oneshot::channel();
            current.pending.insert(
                id.as_str().to_owned(),
                Pending {
                    answer: tx,
                    deadline,
                    written: false,
                },
            );
            let gate = WriteGate {
                state: Arc::downgrade(&self.state),
                seq: current.seq,
                id: id.as_str().to_owned(),
            };
            let frame = HostFrame::ScreenTabRequest {
                id: id.clone(),
                thread_key,
                request,
            };
            if !(current.sink)(frame, gate) {
                // The connection is gone before the frame was queued: nothing was sent.
                current.pending.remove(id.as_str());
                let gone = state.current.take();
                drop(state);
                drop(gone);
                return TabSend::Unavailable;
            }
            let guard = PendingGuard {
                state: &self.state,
                seq: current.seq,
                id: id.as_str().to_owned(),
            };
            (rx, guard)
        };
        let outcome = match tokio::time::timeout_at(deadline, answer).await {
            Ok(Ok(Answer::Outcome(outcome))) => outcome,
            Ok(Ok(Answer::NotSent)) => return TabSend::NotSent,
            // Replaced or closed after it was written.
            Ok(Err(_)) => return TabSend::NoAnswer,
            Err(_) => {
                return match guard.take() {
                    Some(false) => TabSend::NotSent,
                    _ => TabSend::NoAnswer,
                };
            }
        };
        if let (Some(tab), true, ScreenTabOutcome::Ok { .. }) = (tab.as_ref(), closes, &outcome) {
            self.state.lock().unwrap().learn(tab, true);
        }
        TabSend::Answered(outcome)
    }
}

/// A scripted desktop attached to a relay, for P3-S tests. Not used by production code.
#[cfg(test)]
pub(crate) mod fake {
    use super::*;

    type Answer = dyn Fn(&ScreenTabRequest) -> Option<ScreenTabOutcome> + Send + Sync;

    /// Records every request the relay sends and answers each with the script's outcome (None:
    /// never answers).
    pub(crate) struct FakeDesktop {
        pub seq: u64,
        pub sent: Arc<Mutex<Vec<(String, String, ScreenTabRequest)>>>,
    }

    pub(crate) const EPOCH: &str = "0123456789abcdef0123456789abcdef";

    impl FakeDesktop {
        pub(crate) fn attach(
            relay: &Arc<TabRelay>,
            answer: impl Fn(&ScreenTabRequest) -> Option<ScreenTabOutcome> + Send + Sync + 'static,
        ) -> Self {
            let sent: Arc<Mutex<Vec<(String, String, ScreenTabRequest)>>> = Arc::default();
            let answer: Arc<Answer> = Arc::new(answer);
            let weak = Arc::downgrade(relay);
            let seq_cell = Arc::new(OnceLock::<u64>::new());
            let (log, seq_for_sink) = (sent.clone(), seq_cell.clone());
            // The sink runs under the relay's lock, like the real connection's queue: the
            // "socket writer" is a task that passes the gate first, as ws does.
            let sink: RelaySink = Arc::new(move |frame, gate: WriteGate| {
                let HostFrame::ScreenTabRequest {
                    id,
                    thread_key,
                    request,
                } = frame
                else {
                    return true;
                };
                let (log, answer, weak, seq) = (
                    log.clone(),
                    answer.clone(),
                    weak.clone(),
                    seq_for_sink.clone(),
                );
                tokio::spawn(async move {
                    if !gate.admit() {
                        return;
                    }
                    log.lock().unwrap().push((
                        id.as_str().to_owned(),
                        thread_key.as_str().to_owned(),
                        request.clone(),
                    ));
                    if let (Some(outcome), Some(relay), Some(seq)) =
                        (answer(&request), weak.upgrade(), seq.get())
                    {
                        relay.reply(*seq, &id, outcome);
                    }
                });
                true
            });
            let seq = relay.attach(ScreenRelayEpoch::new(EPOCH).unwrap(), sink);
            seq_cell.set(seq).unwrap();
            Self { seq, sent }
        }

        pub(crate) fn requests(&self) -> Vec<(String, String, ScreenTabRequest)> {
            self.sent.lock().unwrap().clone()
        }
    }

    pub(crate) fn tab(thread_key: &str, tab_id: &str, generation: u64) -> ScreenTabRef {
        ScreenTabRef {
            thread_id: ThreadId::new(thread_key),
            tab_id: goat2_contracts::screen_relay::ScreenRelayTabId::new(tab_id).unwrap(),
            generation,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{EPOCH, FakeDesktop, tab};
    use super::*;
    use goat2_contracts::screen_relay::{ScreenRelayUrl, ScreenTabUnknownReason};
    use serde_json::json;
    use std::time::Duration;

    fn relay() -> Arc<TabRelay> {
        let relay = Arc::new(TabRelay::with_credential(new_credential()));
        relay.set_environment("env".into());
        relay
    }

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(5)
    }

    fn open() -> ScreenTabRequest {
        ScreenTabRequest::Open {
            url: ScreenRelayUrl::new("http://localhost:3000").unwrap(),
        }
    }

    fn ok() -> ScreenTabOutcome {
        ScreenTabOutcome::Ok {
            tab_ref: None,
            value: None,
            truncated: false,
            receipt: None,
        }
    }

    #[test]
    fn minted_credentials_are_43_base64url_characters_and_differ() {
        let (a, b) = (new_credential(), new_credential());
        assert_ne!(a, b);
        for c in [&a, &b] {
            assert!(
                goat2_contracts::screen_relay::ScreenRelayCredential::new(c.as_str()).is_some(),
                "{c}"
            );
        }
        assert!(!format!("{:?}", TabRelay::with_credential(a.clone())).contains(&a));
    }

    /// The credential is checked before the version, so a caller without it learns nothing else;
    /// a missing or malformed credential is not_authorized (never a parse error).
    #[test]
    fn attach_checks_the_credential_first_then_the_version() {
        let relay = relay();
        let right = relay.credential_for_host_json().to_owned();
        let wrong = new_credential();
        let cases = [
            (json!({"version":1}), Err(AttachRefusal::NotAuthorized)),
            (
                json!({"version":1,"relayCredential":null}),
                Err(AttachRefusal::NotAuthorized),
            ),
            (
                json!({"version":1,"relayCredential":"short"}),
                Err(AttachRefusal::NotAuthorized),
            ),
            (
                json!({"version":1,"relayCredential":wrong}),
                Err(AttachRefusal::NotAuthorized),
            ),
            (
                json!({"version":256,"relayCredential":wrong}),
                Err(AttachRefusal::NotAuthorized),
            ),
            (
                json!({"version":2,"relayCredential":right}),
                Err(AttachRefusal::VersionUnsupported),
            ),
            (
                json!({"version":"1","relayCredential":right}),
                Err(AttachRefusal::VersionUnsupported),
            ),
            (
                json!({"relayCredential":right}),
                Err(AttachRefusal::VersionUnsupported),
            ),
            (json!({"version":1,"relayCredential":right}), Ok(())),
        ];
        for (frame, expected) in cases {
            assert_eq!(relay.check_attach(&frame), expected, "{frame}");
        }
    }

    #[tokio::test]
    async fn nothing_is_sent_without_an_attachment_or_a_machine_id() {
        let relay = relay();
        assert!(matches!(
            relay.send(&ThreadId::new("t"), open(), soon()).await,
            TabSend::Unavailable
        ));
        let unnamed = Arc::new(TabRelay::with_credential(new_credential()));
        let desktop = FakeDesktop::attach(&unnamed, |_| Some(ok()));
        assert!(matches!(
            unnamed.send(&ThreadId::new("t"), open(), soon()).await,
            TabSend::Unavailable
        ));
        assert!(desktop.requests().is_empty());
    }

    #[tokio::test]
    async fn requests_carry_the_epoch_attachment_and_sequence_and_the_scoped_thread() {
        let relay = relay();
        let desktop = FakeDesktop::attach(&relay, |_| Some(ok()));
        for _ in 0..2 {
            assert!(matches!(
                relay.send(&ThreadId::new("t"), open(), soon()).await,
                TabSend::Answered(ScreenTabOutcome::Ok { .. })
            ));
        }
        let ids: Vec<_> = desktop
            .requests()
            .into_iter()
            .map(|(id, key, _)| (id, key))
            .collect();
        assert_eq!(
            ids,
            vec![
                (format!("{EPOCH}.host{}:1", desktop.seq), "env:t".to_owned()),
                (format!("{EPOCH}.host{}:2", desktop.seq), "env:t".to_owned()),
            ]
        );
    }

    /// A newer attachment replaces the older: a request in flight on the old one ends without an
    /// answer (possibly landed), and a late answer from the old connection is dropped.
    #[tokio::test]
    async fn a_newer_attachment_ends_the_older_ones_requests_without_an_answer() {
        let relay = relay();
        let old = FakeDesktop::attach(&relay, |_| None);
        let pending = {
            let relay = relay.clone();
            tokio::spawn(async move { relay.send(&ThreadId::new("t"), open(), soon()).await })
        };
        while old.requests().is_empty() {
            tokio::task::yield_now().await;
        }
        let new = FakeDesktop::attach(&relay, |_| Some(ok()));
        assert!(matches!(pending.await.unwrap(), TabSend::NoAnswer));
        let (old_id, _, _) = old.requests().remove(0);
        let old_id = ScreenRelayRequestId::new(old_id).unwrap();
        assert!(!relay.reply(old.seq, &old_id, ok()));
        assert!(matches!(
            relay.send(&ThreadId::new("t"), open(), soon()).await,
            TabSend::Answered(_)
        ));
        assert_eq!(new.requests().len(), 1);
        assert!(new.requests()[0].0.contains(&format!(".host{}:1", new.seq)));
        relay.detach(old.seq);
        assert!(
            relay.is_attached(),
            "an old connection's close leaves the newer attachment"
        );
        relay.detach(new.seq);
        assert!(!relay.is_attached());
    }

    #[tokio::test]
    async fn a_request_past_its_deadline_ends_without_an_answer_and_is_forgotten() {
        let relay = relay();
        let desktop = FakeDesktop::attach(&relay, |_| None);
        let deadline = Instant::now() + Duration::from_millis(50);
        assert!(matches!(
            relay.send(&ThreadId::new("t"), open(), deadline).await,
            TabSend::NoAnswer
        ));
        let id = ScreenRelayRequestId::new(desktop.requests()[0].0.clone()).unwrap();
        assert!(
            !relay.reply(desktop.seq, &id, ok()),
            "a late answer is dropped"
        );
    }

    /// The host refuses, before sending, a tab of another thread and a tab the desktop reported
    /// closed; an event for a tab of another thread changes nothing.
    #[tokio::test]
    async fn foreign_and_closed_tabs_are_refused_before_sending() {
        let relay = relay();
        let desktop = FakeDesktop::attach(&relay, |_| Some(ok()));
        let thread = ThreadId::new("t");
        let observe = |tab_ref| ScreenTabRequest::Observe {
            tab_ref,
            limits: None,
        };
        let refused = |send: TabSend| match send {
            TabSend::Answered(ScreenTabOutcome::Refused { reason, .. }) => Some(reason),
            _ => None,
        };
        assert_eq!(
            refused(
                relay
                    .send(&thread, observe(tab("env:other", "a", 1)), soon())
                    .await
            ),
            Some(ScreenTabRefusalReason::NotOwner)
        );
        let key = ScreenRelayThreadKey::new("env:other").unwrap();
        assert!(!relay.event(
            desktop.seq,
            &key,
            &tab("env:t", "a", 1),
            &ScreenTabEventKind::State,
            Some(&ScreenTabReset::Closed)
        ));
        assert!(
            relay
                .send(&thread, observe(tab("env:t", "a", 1)), soon())
                .await
                .is_answered_ok()
        );
        let key = ScreenRelayThreadKey::new("env:t").unwrap();
        assert!(relay.event(
            desktop.seq,
            &key,
            &tab("env:t", "a", 1),
            &ScreenTabEventKind::State,
            Some(&ScreenTabReset::Closed)
        ));
        assert_eq!(
            refused(
                relay
                    .send(&thread, observe(tab("env:t", "a", 1)), soon())
                    .await
            ),
            Some(ScreenTabRefusalReason::TabClosed)
        );
        // A close the desktop confirmed is remembered the same way.
        let close = ScreenTabRequest::Close {
            tab_ref: tab("env:t", "b", 1),
        };
        assert!(relay.send(&thread, close, soon()).await.is_answered_ok());
        assert_eq!(
            refused(
                relay
                    .send(&thread, observe(tab("env:t", "b", 1)), soon())
                    .await
            ),
            Some(ScreenTabRefusalReason::TabClosed)
        );
        assert_eq!(
            desktop.requests().len(),
            2,
            "only the two allowed requests left"
        );
    }

    #[tokio::test]
    async fn a_closed_connection_means_nothing_was_sent() {
        let relay = relay();
        relay.attach(
            ScreenRelayEpoch::new(EPOCH).unwrap(),
            Arc::new(|_, _| false),
        );
        assert!(matches!(
            relay.send(&ThreadId::new("t"), open(), soon()).await,
            TabSend::Unavailable
        ));
        assert!(!relay.is_attached());
    }

    #[tokio::test]
    async fn unknown_answers_pass_through_unchanged() {
        let relay = relay();
        let _desktop = FakeDesktop::attach(&relay, |_| {
            Some(ScreenTabOutcome::Unknown {
                reason: ScreenTabUnknownReason::LostChannel,
            })
        });
        match relay.send(&ThreadId::new("t"), open(), soon()).await {
            TabSend::Answered(outcome) => assert!(!outcome.nothing_sent()),
            other => panic!("{other:?}"),
        }
    }

    /// A sink that queues frames but never writes them: its gates wait for the test.
    fn holding(relay: &Arc<TabRelay>) -> (u64, Arc<Mutex<Vec<WriteGate>>>) {
        let gates: Arc<Mutex<Vec<WriteGate>>> = Arc::default();
        let held = gates.clone();
        let seq = relay.attach(
            ScreenRelayEpoch::new(EPOCH).unwrap(),
            Arc::new(move |_, gate| {
                held.lock().unwrap().push(gate);
                true
            }),
        );
        (seq, gates)
    }

    /// Review P1 (9741043c): a request still queued when its deadline passes is never written
    /// and ends NotSent; its gate refuses the writer afterwards.
    #[tokio::test]
    async fn a_request_still_queued_at_its_deadline_is_never_written() {
        let relay = relay();
        let (_, gates) = holding(&relay);
        let deadline = Instant::now() + Duration::from_millis(50);
        assert!(matches!(
            relay.send(&ThreadId::new("t"), open(), deadline).await,
            TabSend::NotSent
        ));
        let gate = gates.lock().unwrap().pop().unwrap();
        assert!(!gate.admit());
    }

    /// A queued request whose attachment is replaced before it is written ends NotSent, and the
    /// old connection's writer can no longer write it; an already written one ends NoAnswer.
    #[tokio::test]
    async fn replacement_settles_unwritten_requests_as_not_sent_and_written_ones_as_no_answer() {
        let relay = relay();
        let (_, gates) = holding(&relay);
        let send = |relay: &Arc<TabRelay>| {
            let relay = relay.clone();
            tokio::spawn(async move { relay.send(&ThreadId::new("t"), open(), soon()).await })
        };
        let unwritten = send(&relay);
        let written = send(&relay);
        while gates.lock().unwrap().len() < 2 {
            tokio::task::yield_now().await;
        }
        let second = gates.lock().unwrap().pop().unwrap();
        assert!(second.admit());
        let _new = FakeDesktop::attach(&relay, |_| None);
        assert!(matches!(unwritten.await.unwrap(), TabSend::NotSent));
        assert!(matches!(written.await.unwrap(), TabSend::NoAnswer));
        assert!(!gates.lock().unwrap().pop().unwrap().admit());
    }

    /// A stopped cell drops its wait: the request is taken off the attachment, so an unwritten
    /// one is never written and a late answer to a written one is dropped.
    #[tokio::test]
    async fn a_dropped_wait_takes_its_request_off_the_attachment() {
        let relay = relay();
        let (seq, gates) = holding(&relay);
        let waiting = {
            let relay = relay.clone();
            tokio::spawn(async move { relay.send(&ThreadId::new("t"), open(), soon()).await })
        };
        while gates.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
        waiting.abort();
        let _ = waiting.await;
        assert!(!gates.lock().unwrap().pop().unwrap().admit());
        let id = ScreenRelayRequestId::new(format!("{EPOCH}.host{seq}:1")).unwrap();
        assert!(!relay.reply(seq, &id, ok()));
    }

    /// Review P2: a generation older than one an event showed is refused before sending.
    #[tokio::test]
    async fn a_replaced_page_makes_older_generations_stale_before_sending() {
        let relay = relay();
        let desktop = FakeDesktop::attach(&relay, |_| Some(ok()));
        let key = ScreenRelayThreadKey::new("env:t").unwrap();
        assert!(relay.event(
            desktop.seq,
            &key,
            &tab("env:t", "a", 2),
            &ScreenTabEventKind::State,
            Some(&ScreenTabReset::GuestReplaced)
        ));
        let observe = |generation| ScreenTabRequest::Observe {
            tab_ref: tab("env:t", "a", generation),
            limits: None,
        };
        assert!(matches!(
            relay.send(&ThreadId::new("t"), observe(1), soon()).await,
            TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::StaleGeneration,
                ..
            })
        ));
        assert!(
            relay
                .send(&ThreadId::new("t"), observe(2), soon())
                .await
                .is_answered_ok()
        );
        assert_eq!(desktop.requests().len(), 1);
    }

    /// Round 2 split (05a7a2cd): with the switch off no desktop attaches, even with the right
    /// credential, and the answer says so before anything else is checked.
    #[test]
    fn a_switched_off_relay_refuses_every_attach() {
        let relay = TabRelay::with_credential(new_credential()).disabled();
        let right = relay.credential_for_host_json().to_owned();
        for frame in [json!({"version":1,"relayCredential":right}), json!({})] {
            assert_eq!(relay.check_attach(&frame), Err(AttachRefusal::Disabled));
        }
        assert!(!TabPort::enabled(&relay));
        assert_eq!(AttachRefusal::Disabled.reason(), "not_available");
    }
    impl TabSend {
        fn is_answered_ok(&self) -> bool {
            matches!(self, TabSend::Answered(ScreenTabOutcome::Ok { .. }))
        }
    }
}
