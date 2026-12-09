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
    PermissionGuideOutcome, PermissionGuidePermission, PermissionGuideTarget, SCREEN_RELAY_VERSION,
    ScreenRelayEpoch, ScreenRelayRequestId, ScreenRelayThreadKey, ScreenTabController,
    ScreenTabEventKind, ScreenTabOutcome, ScreenTabRef, ScreenTabRefusalReason, ScreenTabRequest,
    ScreenTabReset,
};
use goat2_contracts::subscribe::{BrowserTabOwner, HostFrame};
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

/// The desktop's capability to show the macOS permission guide (C5-44).
pub const PERMISSION_GUIDE_CAPABILITY: &str = "permission_guide";

/// The desktop's capability to enforce the blocked browser hosts each request carries (Track 6A-2). While the list is
/// non-empty, an attachment without it gets no tab request (refused blocked_hosts_unsupported, nothing sent).
pub const BLOCKED_HOSTS_CAPABILITY: &str = "blocked_browser_hosts";

/// Local environment id shared by host screen_relay and web's right-panel preview (`GOAT2_ENVIRONMENT_ID`).
pub const LOCAL_SCREEN_ENVIRONMENT_ID: &str = "goat2-local";

/// Longest a ClosePermissionGuide frame may take to write before the connection is dropped (it
/// carries no deadline of its own).
const CLOSE_WRITE: std::time::Duration = std::time::Duration::from_secs(5);

/// Guide ids an attachment may still have open (closed ones are forgotten), oldest first.
const GUIDES_KEPT: usize = 64;

/// How a permission guide request ended (C5-44, same rules as [TabSend]).
#[derive(Debug)]
pub enum GuideSend {
    /// No desktop is attached, or the attached one did not list "permission_guide": nothing was
    /// sent.
    Unavailable,
    /// Queued but never written (deadline, replacement): nothing was sent.
    NotSent,
    /// The desktop answered. Refused proves nothing was shown.
    Answered {
        id: String,
        outcome: PermissionGuideOutcome,
    },
    /// Written, but no answer in time: the guide may be showing, so it is closed later like a
    /// shown one; never resent.
    NoAnswer { id: String },
}

impl GuideSend {
    /// The guide's id when one may be open (shown, an unknown outcome kind, or no answer), for
    /// a later [TabRelay::close_permission_guide]; None when nothing was shown.
    pub fn open_id(&self) -> Option<&str> {
        match self {
            Self::Answered {
                outcome:
                    PermissionGuideOutcome::Refused { .. } | PermissionGuideOutcome::AlreadyGranted {},
                ..
            }
            | Self::Unavailable
            | Self::NotSent => None,
            Self::Answered { id, .. } | Self::NoAnswer { id } => Some(id),
        }
    }
}

/// What screen cells use to reach a thread's desktop tabs.
#[async_trait]
pub trait TabPort: Send + Sync {
    /// Whether the relay takes desktops at all (the GOAT2_SCREEN_RELAY switch).
    fn enabled(&self) -> bool {
        true
    }
    /// Why no browser can serve a call right now, when the port knows (asked only after a send
    /// answered [TabSend::Unavailable]). None keeps the generic "no desktop browser" refusal.
    fn unavailable_reason(&self) -> Option<TabUnavailableReason> {
        None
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
    /// Send one request with the thread's authorized local upload roots (used by headless
    /// `@goat2/browser-helper` defense-in-depth upload containment).
    async fn send_with_upload_roots(
        &self,
        thread: &ThreadId,
        request: ScreenTabRequest,
        deadline: Instant,
        _upload_roots: &[std::path::PathBuf],
    ) -> TabSend {
        self.send(thread, request, deadline).await
    }
    /// Looks up a previously captured surface-icon SHA-256 hash for `tab_id` whose recorded
    /// `http`/`https` origin exactly matches `url`'s origin.
    fn favicon_hash_for_tab(
        &self,
        _thread: &ThreadId,
        _tab_id: &str,
        _url: &str,
    ) -> Option<String> {
        None
    }
}

/// A structured reason for [TabSend::Unavailable], surfaced to agents as the error code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabUnavailableReason {
    /// No desktop browser is attached and the headless helper found no installed browser
    /// (browser-helper `browser_not_installed`, apps/browser-helper/PROTOCOL.md).
    BrowserNotInstalled,
    /// No desktop browser is attached and the headless helper is not ready.
    HelperUnavailable,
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

/// Asked by the socket writer right before it writes a request frame. It admits the frame (and
/// from then on the request may have landed) only while the request is still pending on the
/// same attachment, its deadline has not passed and its tab is not known stale or closed; it
/// then stamps the frame's budgetMs with the time left and returns the deadline, which bounds
/// the write itself (the writer drops the connection rather than finish a write past it).
pub struct WriteGate {
    state: Weak<Mutex<State>>,
    seq: u64,
    /// The pending request this frame carries; None for a ClosePermissionGuide or a
    /// ScreenTabCancel, which have no answer and no deadline of their own.
    id: Option<String>,
}

impl std::fmt::Debug for WriteGate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WriteGate")
    }
}

impl WriteGate {
    pub fn admit(self, frame: &mut HostFrame) -> Option<Instant> {
        let state = self.state.upgrade()?;
        let mut guard = state.lock().unwrap();
        let state = &mut *guard;
        let Some(id) = self.id else {
            // A close or a cancel goes only to the attachment it was queued for.
            state.current.as_ref().filter(|a| a.seq == self.seq)?;
            return Some(Instant::now() + CLOSE_WRITE);
        };
        let (deadline, tab) = {
            let pending = state
                .current
                .as_ref()
                .filter(|a| a.seq == self.seq)?
                .pending
                .get(&id)?;
            (pending.deadline, pending.tab.clone())
        };
        let now = Instant::now();
        if now >= deadline {
            return None;
        }
        let current = state.current.as_mut()?;
        // A tab that went stale or closed while this request waited in the queue is refused
        // here, before anything is written.
        if let Some(reason) = tab.as_ref().and_then(|t| tab_refusal(&state.tabs, t)) {
            if let Some(pending) = current.pending.remove(&id) {
                let _ = pending
                    .answer
                    .send(Answer::Outcome(ScreenTabOutcome::Refused {
                        reason,
                        receipt: None,
                    }));
            }
            return None;
        }
        let pending = current.pending.get_mut(&id)?;
        if let HostFrame::ScreenTabRequest {
            budget_ms,
            deadline_at_ms,
            ..
        }
        | HostFrame::ShowPermissionGuide {
            budget_ms,
            deadline_at_ms,
            ..
        } = frame
        {
            let left = deadline.saturating_duration_since(now);
            *budget_ms = u32::try_from(left.as_millis()).unwrap_or(u32::MAX).max(1);
            // The same moment on this machine's wall clock: a desktop that reads the frame late
            // never gets a fresh budget (it refuses at the earlier of the two).
            *deadline_at_ms = std::time::SystemTime::now()
                .checked_add(left)
                .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |at| u64::try_from(at.as_millis()).unwrap_or(u64::MAX));
        }
        pending.written = true;
        Some(deadline)
    }
}

enum Answer {
    Outcome(ScreenTabOutcome),
    Guide(PermissionGuideOutcome),
    NotSent,
}

/// Which answer frame a pending request takes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Tab,
    Guide,
}

struct Pending {
    kind: Kind,
    answer: oneshot::Sender<Answer>,
    deadline: Instant,
    written: bool,
    /// The tab the request names (rechecked at write admission).
    tab: Option<ScreenTabRef>,
    /// The request id a receipt in the answer must name: this request's own id, or for a
    /// receipt lookup the id it asks about.
    receipt_for: String,
}

struct Attachment {
    seq: u64,
    epoch: ScreenRelayEpoch,
    next_request: u64,
    sink: RelaySink,
    pending: HashMap<String, Pending>,
    /// The attach listed "permission_guide".
    guide: bool,
    /// The attach listed [BLOCKED_HOSTS_CAPABILITY].
    blocked_hosts: bool,
    /// Guides this attachment may still show (shown or unanswered), each closed at most once.
    open_guides: VecDeque<String>,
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
    owners: HashMap<TabKey, TabOwner>,
    owner_sequence: u64,
    owners_poisoned: bool,
}

/// Latest live tab ownership, scoped to the desktop's thread key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabOwner {
    pub tab_ref: ScreenTabRef,
    pub owner: BrowserTabOwner,
    pub sequence: u64,
    pub closed: bool,
    pub title: Option<String>,
    pub url: Option<String>,
    controller: Option<ScreenTabController>,
}

#[cfg(test)]
impl TabOwner {
    pub(crate) fn for_test(
        tab_ref: ScreenTabRef,
        owner: BrowserTabOwner,
        sequence: u64,
        closed: bool,
    ) -> Self {
        Self {
            tab_ref,
            owner,
            sequence,
            closed,
            title: None,
            url: None,
            controller: None,
        }
    }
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

    /// A refusal the host can give before sending (see [tab_refusal]).
    fn refusal(&self, tab: &ScreenTabRef) -> Option<ScreenTabRefusalReason> {
        tab_refusal(&self.tabs, tab)
    }
}

/// An older generation than one already seen, or a closed tab: refused before sending.
fn tab_refusal(
    tabs: &HashMap<TabKey, (u64, bool)>,
    tab: &ScreenTabRef,
) -> Option<ScreenTabRefusalReason> {
    let (generation, closed) = tabs.get(&tab_key(tab))?;
    if tab.generation < *generation {
        Some(ScreenTabRefusalReason::StaleGeneration)
    } else if tab.generation == *generation && *closed {
        Some(ScreenTabRefusalReason::TabClosed)
    } else {
        None
    }
}

/// True for desktop OS targets where GOAT ships screen relay and cross-OS CUA readiness
/// (`macos`, `windows`, `linux`; `WL-101` / `WL-201` / `WL-301`).
pub fn is_supported_relay_os(os: &str) -> bool {
    matches!(os, "macos" | "windows" | "linux")
}

/// The relay switch: GOAT2_SCREEN_RELAY "0" off, "1" on, anything else (unset) the platform
/// default, on for supported desktop platforms (`macos` | `windows` | `linux`), off elsewhere.
pub fn relay_switch(value: Option<&str>, platform_default: bool) -> bool {
    match value {
        Some("0") => false,
        Some("1") => true,
        _ => platform_default,
    }
}

pub struct TabRelay {
    credential: String,
    /// Random per host start (16 hex, not secret): request ids name it, so a restarted host
    /// never reuses an id the desktop's receipt ledger still holds (review r1 P1 on df50d014).
    start: String,
    /// The switch ([relay_switch]): on by default on macOS (GOAT 2 Dev, owner 2026-12-01),
    /// GOAT2_SCREEN_RELAY=0 turns it off, =1 turns it on elsewhere.
    enabled: std::sync::atomic::AtomicBool,
    /// This host can serve the permission guide (C5-44 / WL-101 / WL-201): supported desktop OSes.
    guide_platform: std::sync::atomic::AtomicBool,
    /// Wakes the host_status feed when a desktop attaches or goes (screenRelayReady).
    on_change: OnceLock<Box<dyn Fn() + Send + Sync>>,
    environment: OnceLock<String>,
    state: Arc<Mutex<State>>,
    owners_tx: tokio::sync::broadcast::Sender<TabOwner>,
    /// Synchronous gate-generation signal bumped immediately on local human takeover, tab close,
    /// or indeterminate owner transitions so mid-flight/queued live browser JPEGs are fenced
    /// without waiting for an async broadcast consumer.
    live_frames_signal: OnceLock<Arc<super::live_frames::LiveStateSignal>>,
    surface_icon_store: OnceLock<super::supervisor::SurfaceIconStoreFn>,
    /// Bounded in-memory `(thread_key, tab_id) -> (origin, sha256_hash)` map populated by
    /// side-channel `ScreenTabFavicon` frames; never retains raw base64 bytes.
    tab_favicons: Mutex<HashMap<(String, String), (String, String)>>,
    /// The person's agent browser policy (Track 6A-2), set by [super::browser_helper::FallbackTabPort]; stamped on
    /// every request and pushed to a capable attachment on each change and on attach. Permissive until set: the
    /// supervisor's tab gate denies until the host installs its policy.
    browser_policy: Mutex<goat2_contracts::screen_relay::ScreenBrowserPolicy>,
    /// Signalled on every attach (Track 6A-2): the policy watcher tears down an incapable desktop that attaches while
    /// the policy is restrictive, not only one that is attached when the policy changes.
    attach_signal: Arc<tokio::sync::Notify>,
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
        | ScreenTabRequest::Logs { tab_ref, .. }
        | ScreenTabRequest::Click { tab_ref, .. }
        | ScreenTabRequest::Hover { tab_ref, .. }
        | ScreenTabRequest::TypeText { tab_ref, .. }
        | ScreenTabRequest::PressKey { tab_ref, .. }
        | ScreenTabRequest::Scroll { tab_ref, .. }
        | ScreenTabRequest::SetValue { tab_ref, .. }
        | ScreenTabRequest::Drag { tab_ref, .. }
        | ScreenTabRequest::SelectText { tab_ref, .. }
        | ScreenTabRequest::VerifyState { tab_ref, .. }
        | ScreenTabRequest::Screenshot { tab_ref, .. }
        | ScreenTabRequest::LiveFrame { tab_ref, .. }
        | ScreenTabRequest::HumanTakeControl { tab_ref }
        | ScreenTabRequest::HumanReleaseControl { tab_ref }
        | ScreenTabRequest::HumanInput { tab_ref, .. }
        | ScreenTabRequest::Claim { tab_ref }
        | ScreenTabRequest::Keep { tab_ref, .. }
        | ScreenTabRequest::Reload { tab_ref, .. }
        | ScreenTabRequest::Status { tab_ref }
        | ScreenTabRequest::ReadPage { tab_ref, .. }
        | ScreenTabRequest::Select { tab_ref, .. }
        | ScreenTabRequest::WaitFor { tab_ref, .. }
        | ScreenTabRequest::Evaluate { tab_ref, .. }
        | ScreenTabRequest::Dialog { tab_ref, .. }
        | ScreenTabRequest::Upload { tab_ref, .. }
        | ScreenTabRequest::Fetch { tab_ref, .. }
        | ScreenTabRequest::Emulate { tab_ref, .. }
        | ScreenTabRequest::Network { tab_ref, .. }
        | ScreenTabRequest::WsFrames { tab_ref, .. }
        | ScreenTabRequest::Analyze { tab_ref }
        | ScreenTabRequest::WaitForFunction { tab_ref, .. }
        | ScreenTabRequest::WaitForDownload { tab_ref, .. }
        | ScreenTabRequest::Pdf { tab_ref, .. }
        | ScreenTabRequest::ExportHar { tab_ref, .. }
        | ScreenTabRequest::Route { tab_ref, .. }
        | ScreenTabRequest::Unroute { tab_ref, .. }
        | ScreenTabRequest::FillSecret { tab_ref, .. }
        | ScreenTabRequest::FillLogin { tab_ref, .. }
        | ScreenTabRequest::FillCard { tab_ref, .. } => Some(tab_ref),
        ScreenTabRequest::Open { .. }
        | ScreenTabRequest::OpenWithProfile { .. }
        | ScreenTabRequest::ListTabs {}
        | ScreenTabRequest::SelectTab { .. }
        | ScreenTabRequest::Receipt { .. }
        | ScreenTabRequest::Unknown(_) => None,
    }
}

/// How [TabRelay::queue_and_wait] ended.
enum Queued {
    Answer(Answer),
    NotSent,
    NoAnswer,
    Unavailable,
}

/// Removes a request still pending when its waiter goes away (a stopped cell drops the wait);
/// a request never written then is never written, and a written screen tab request is followed
/// by one ScreenTabCancel so the desktop starts none of its remaining steps (GOAT 1 #1303).
struct PendingGuard<'a> {
    relay: &'a TabRelay,
    seq: u64,
    id: String,
}

impl PendingGuard<'_> {
    /// Takes the request off the attachment; whether it had been written.
    fn take(&self) -> Option<bool> {
        let mut state = self.relay.state.lock().unwrap();
        let current = state.current.as_mut().filter(|a| a.seq == self.seq)?;
        current.pending.remove(&self.id).map(|p| p.written)
    }
}

impl Drop for PendingGuard<'_> {
    /// Only a waiter that goes away unsettled finds its request still pending here: an answer,
    /// the deadline ([Self::take]), the write gate and a replacement all remove it first.
    fn drop(&mut self) {
        let mut state = self.relay.state.lock().unwrap();
        let Some(current) = state.current.as_mut().filter(|a| a.seq == self.seq) else {
            return;
        };
        let Some(pending) = current.pending.remove(&self.id) else {
            return;
        };
        if !pending.written || pending.kind != Kind::Tab {
            return;
        }
        let Some(id) = ScreenRelayRequestId::new(self.id.clone()) else {
            return;
        };
        let gate = WriteGate {
            state: Arc::downgrade(&self.relay.state),
            seq: self.seq,
            id: None,
        };
        if !(current.sink)(HostFrame::ScreenTabCancel { id }, gate) {
            drop(state.current.take());
            self.relay.unknown_owners(&mut state);
            drop(state);
            self.relay.changed();
        }
    }
}

impl TabRelay {
    /// The host's relay, switched by GOAT2_SCREEN_RELAY ([relay_switch]).
    pub fn new() -> Self {
        let mut relay = Self::with_credential(new_credential());
        relay.enabled = std::sync::atomic::AtomicBool::new(relay_switch(
            std::env::var("GOAT2_SCREEN_RELAY").ok().as_deref(),
            is_supported_relay_os(std::env::consts::OS),
        ));
        relay
    }

    /// Called whenever a desktop attaches or its attachment ends (the host wakes host_status).
    pub fn set_on_change(&self, on_change: Box<dyn Fn() + Send + Sync>) {
        let _ = self.on_change.set(on_change);
    }

    fn changed(&self) {
        if let Some(on_change) = self.on_change.get() {
            on_change();
        }
    }

    /// Attaches the browser live-frames synchronous gate signal (called by [BrowserLiveFramesHub]).
    pub fn set_live_frames_signal(&self, signal: Arc<super::live_frames::LiveStateSignal>) {
        let _ = self.live_frames_signal.set(signal);
    }

    /// Attaches the bounded host PNG surface-icon store callback (called once at host startup).
    pub fn set_surface_icon_store(&self, store: super::supervisor::SurfaceIconStoreFn) {
        let _ = self.surface_icon_store.set(store);
    }

    /// Stores a side-channel desktop tab favicon PNG by SHA-256 hash and remembers `(origin, hash)`
    /// for `(thread_key, tab_id)`. Never retains raw base64 bytes in memory.
    pub fn record_tab_favicon(&self, thread_key: &str, tab_id: &str, origin: &str, data_url: &str) {
        let Some(clean_origin) = super::supervisor::safe_http_origin(origin) else {
            return;
        };
        let Some(store) = self.surface_icon_store.get() else {
            return;
        };
        let Some(hash) = store(data_url) else {
            return;
        };
        let mut map = self.tab_favicons.lock().unwrap_or_else(|e| e.into_inner());
        let key = (thread_key.to_owned(), tab_id.to_owned());
        if map.len() >= 512 && !map.contains_key(&key) {
            map.clear();
        }
        map.insert(key, (clean_origin, hash));
    }

    /// The agent browser policy requests carry now (Track 6A-2).
    pub fn browser_policy(&self) -> goat2_contracts::screen_relay::ScreenBrowserPolicy {
        self.browser_policy.lock().unwrap().clone()
    }

    /// Installs a new agent browser policy (Track 6A-2) and pushes it to the attachment if it listed
    /// [BLOCKED_HOSTS_CAPABILITY]. Returns false when the attachment cannot enforce a restrictive policy: the caller
    /// tears its agent tabs down ([Self::open_tabs] and Close requests, which an older desktop still serves).
    pub fn set_browser_policy(
        &self,
        policy: goat2_contracts::screen_relay::ScreenBrowserPolicy,
    ) -> bool {
        *self.browser_policy.lock().unwrap() = policy.clone();
        let mut state = self.state.lock().unwrap();
        let Some(current) = state.current.as_ref() else {
            return true;
        };
        if !current.blocked_hosts {
            return !policy.is_restrictive();
        }
        if !self.queue_policy(current, policy) {
            drop(state.current.take());
            self.unknown_owners(&mut state);
            drop(state);
            self.changed();
        }
        true
    }

    /// Tabs the attached desktop has shown open (newest generation not closed), for a policy teardown.
    pub fn open_tabs(&self) -> Vec<ScreenTabRef> {
        let state = self.state.lock().unwrap();
        state
            .tabs
            .iter()
            .filter(|(_, (_, closed))| !closed)
            .filter_map(|((thread, tab), (generation, _))| {
                Some(ScreenTabRef {
                    thread_id: ThreadId::new(thread),
                    tab_id: goat2_contracts::screen_relay::ScreenRelayTabId::new(tab)?,
                    generation: *generation,
                })
            })
            .collect()
    }

    /// Wakes on every attach ([Self::attach_with_caps]); a permit is kept when nobody waits.
    pub fn attach_signal(&self) -> Arc<tokio::sync::Notify> {
        self.attach_signal.clone()
    }

    /// False while the attached desktop did not list [BLOCKED_HOSTS_CAPABILITY] and the policy is restrictive: its
    /// agent tabs must be closed. No attachment, a capable one or a permissive policy is true.
    pub fn enforces_policy(&self) -> bool {
        let restrictive = self.browser_policy().is_restrictive();
        let state = self.state.lock().unwrap();
        !restrictive || state.current.as_ref().is_none_or(|a| a.blocked_hosts)
    }

    /// The thread a relay thread key ("<environmentId>:<threadId>") names on this host.
    pub fn thread_of(&self, thread_key: &str) -> Option<ThreadId> {
        let environment = self.environment.get()?;
        thread_key
            .strip_prefix(environment.as_str())?
            .strip_prefix(':')
            .map(ThreadId::new)
    }

    /// Queues one ScreenBrowserPolicy frame for the attachment (called under the state lock).
    fn queue_policy(
        &self,
        current: &Attachment,
        policy: goat2_contracts::screen_relay::ScreenBrowserPolicy,
    ) -> bool {
        let gate = WriteGate {
            state: Arc::downgrade(&self.state),
            seq: current.seq,
            id: None,
        };
        (current.sink)(HostFrame::ScreenBrowserPolicy { policy }, gate)
    }

    /// A relay that takes attachments (tests, and the switch on).
    pub fn with_credential(credential: String) -> Self {
        Self {
            credential,
            start: {
                use rand::RngCore;
                format!("{:016x}", rand::rng().next_u64())
            },
            enabled: std::sync::atomic::AtomicBool::new(true),
            guide_platform: std::sync::atomic::AtomicBool::new(is_supported_relay_os(
                std::env::consts::OS,
            )),
            on_change: OnceLock::new(),
            environment: OnceLock::new(),
            state: Arc::default(),
            owners_tx: tokio::sync::broadcast::channel(4096).0,
            live_frames_signal: OnceLock::new(),
            surface_icon_store: OnceLock::new(),
            tab_favicons: Mutex::new(HashMap::new()),
            browser_policy: Mutex::new(goat2_contracts::screen_relay::ScreenBrowserPolicy {
                generation: 0,
                agent_access: true,
                blocked_browser_hosts: Vec::new(),
            }),
            attach_signal: Arc::new(tokio::sync::Notify::new()),
        }
    }

    /// Whether this host serves the relay (host_status.screenRelay; the GOAT2_SCREEN_RELAY switch).
    pub fn serves(&self) -> bool {
        self.enabled.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Turns attaching off (the switch, and its tests).
    pub fn disabled(self) -> Self {
        self.enabled
            .store(false, std::sync::atomic::Ordering::SeqCst);
        self
    }

    /// Tests on a platform where the relay is off by default turn it on.
    #[cfg(any(test, feature = "test-support"))]
    pub fn serve_for_tests(&self) {
        self.enabled
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.guide_platform
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// host_status.computerUsePermissionGuide (lane G and P3-U, 2026-12-01): true only while
    /// this host serves the relay on a guide platform (macOS) AND the attached desktop listed
    /// "permission_guide", like screenRelayReady. The desktop lists it from its own platform
    /// and packaging, without waiting for this flag. Attach and detach wake host_status.
    pub fn serves_permission_guide(&self) -> bool {
        self.serves()
            && self
                .guide_platform
                .load(std::sync::atomic::Ordering::SeqCst)
            && self
                .state
                .lock()
                .unwrap()
                .current
                .as_ref()
                .is_some_and(|a| a.guide)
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
        if !self.serves() {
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
        self.attach_with(epoch, sink, false)
    }

    /// [Self::attach], recording whether the desktop listed "permission_guide" (C5-44); a guide
    /// is only ever sent to an attachment that did.
    pub fn attach_with(&self, epoch: ScreenRelayEpoch, sink: RelaySink, guide: bool) -> u64 {
        self.attach_with_caps(epoch, sink, guide, false)
    }

    /// [Self::attach_with], also recording whether the desktop listed [BLOCKED_HOSTS_CAPABILITY].
    pub fn attach_with_caps(
        &self,
        epoch: ScreenRelayEpoch,
        sink: RelaySink,
        guide: bool,
        blocked_hosts: bool,
    ) -> u64 {
        let mut state = self.state.lock().unwrap();
        if state.current.is_some() {
            self.unknown_owners(&mut state);
        }
        state.attach_count += 1;
        let seq = state.attach_count;
        // Settled under the lock (Attachment's drop): a deadline racing this replacement sees
        // either the request still pending or its NotSent already sent.
        drop(state.current.replace(Attachment {
            seq,
            epoch,
            next_request: 0,
            sink,
            pending: HashMap::new(),
            guide,
            blocked_hosts,
            open_guides: VecDeque::new(),
        }));
        // Track 6A-2: a capable desktop gets the current policy before any request (its floor reset with this attach).
        if blocked_hosts
            && let Some(current) = state.current.as_ref()
            && !self.queue_policy(current, self.browser_policy())
        {
            drop(state.current.take());
            self.unknown_owners(&mut state);
        }
        drop(state);
        self.attach_signal.notify_one();
        self.changed();
        seq
    }

    /// The connection with this attachment closed.
    pub fn detach(&self, seq: u64) {
        let mut state = self.state.lock().unwrap();
        if state.current.as_ref().is_some_and(|a| a.seq == seq) {
            // Settled under the lock, like a replacement.
            drop(state.current.take());
            self.unknown_owners(&mut state);
            drop(state);
            self.changed();
        }
    }

    pub fn is_attached(&self) -> bool {
        self.state.lock().unwrap().current.is_some()
    }

    /// This relay's owner sequence lifetime, stable across desktop reattachments.
    pub fn owner_epoch(&self) -> &str {
        &self.start
    }

    fn publish_owner(
        &self,
        state: &mut State,
        tab_ref: ScreenTabRef,
        owner: BrowserTabOwner,
        closed: bool,
        controller: Option<&ScreenTabController>,
        _metadata: Option<(&str, &str)>,
    ) {
        let key = tab_key(&tab_ref);
        if !closed && !state.owners.contains_key(&key) && state.owners.len() >= TABS_KEPT {
            // Once a live record can no longer be retained, the host cannot attest to the
            // complete set. Fence all records for this host lifetime rather than guess.
            state.owners_poisoned = true;
            self.unknown_owners(state);
            state.owners.retain(|key, _| state.tabs.contains_key(key));
        }
        let owner = if state.owners_poisoned {
            BrowserTabOwner::Indeterminate
        } else {
            owner
        };
        // Future controller strings are not retained (they can be arbitrarily large); every
        // such report advances the sequence while remaining fail-closed.
        let future = matches!(controller, Some(ScreenTabController::Unknown(_)));
        let human_report = matches!(controller, Some(ScreenTabController::Human));
        let controller = controller
            .filter(|value| !matches!(value, ScreenTabController::Unknown(_)))
            .cloned();
        // Never retain page metadata: the desktop cannot yet prove all frame secrets were read.
        let (title, url) = (None, None);
        if let Some(old) = state.owners.get(&key) {
            if tab_ref.generation < old.tab_ref.generation
                || (old.closed && tab_ref.generation == old.tab_ref.generation)
            {
                return;
            }
            if old.tab_ref.generation == tab_ref.generation
                && old.owner == owner
                && old.closed == closed
                && old.controller == controller
                && old.title == title
                && old.url == url
                && !future
                && !human_report
            {
                return;
            }
        }
        state.owner_sequence += 1;
        let record = TabOwner {
            tab_ref,
            owner,
            sequence: state.owner_sequence,
            closed,
            controller,
            title,
            url,
        };
        if (closed
            || matches!(
                record.owner,
                BrowserTabOwner::Person | BrowserTabOwner::Indeterminate
            ))
            && let Some(signal) = self.live_frames_signal.get()
        {
            signal.bump();
        }
        if closed {
            let _ = self.owners_tx.send(record);
            state.owners.remove(&key);
        } else {
            state.owners.insert(key, record.clone());
            let _ = self.owners_tx.send(record);
        }
    }

    fn unknown_owners(&self, state: &mut State) {
        let live: Vec<_> = state
            .owners
            .values()
            .filter(|entry| !entry.closed)
            .map(|entry| entry.tab_ref.clone())
            .collect();
        for tab in live {
            self.publish_owner(
                state,
                tab,
                BrowserTabOwner::Indeterminate,
                false,
                None,
                None,
            );
        }
    }

    /// Subscribes to all desktop tab ownership/close transitions host-wide.
    pub fn subscribe_owners(&self) -> tokio::sync::broadcast::Receiver<TabOwner> {
        self.owners_tx.subscribe()
    }

    /// Atomically subscribe and get the current records for a thread.
    pub fn watch_owners(
        &self,
        thread: &ThreadId,
    ) -> (Vec<TabOwner>, tokio::sync::broadcast::Receiver<TabOwner>) {
        let state = self.state.lock().unwrap();
        let rx = self.owners_tx.subscribe();
        let key = self.thread_key(thread);
        let owners = state
            .owners
            .values()
            .filter(|entry| {
                !entry.closed
                    && key
                        .as_ref()
                        .is_some_and(|key| entry.tab_ref.thread_id.as_str() == key.as_str())
            })
            .cloned()
            .collect();
        (owners, rx)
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
            Some(p) if p.kind == Kind::Tab && p.written && Instant::now() < p.deadline => {}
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
        let outcome = if receipt.is_some_and(|r| r.request_id.as_str() != pending.receipt_for) {
            ScreenTabOutcome::Unknown {
                reason: goat2_contracts::screen_relay::ScreenTabUnknownReason::NotInLedger,
            }
        } else {
            outcome
        };
        pending.answer.send(Answer::Outcome(outcome)).is_ok()
    }

    /// A permission guide answer from the connection with attachment seq; the same rules as
    /// [Self::reply] (another connection, an id never written, settled, past its deadline, or
    /// a tab request's id: dropped).
    pub fn guide_reply(
        &self,
        seq: u64,
        id: &ScreenRelayRequestId,
        outcome: PermissionGuideOutcome,
    ) -> bool {
        let mut state = self.state.lock().unwrap();
        let Some(current) = state.current.as_mut().filter(|a| a.seq == seq) else {
            return false;
        };
        match current.pending.get(id.as_str()) {
            Some(p) if p.kind == Kind::Guide && p.written && Instant::now() < p.deadline => {}
            _ => return false,
        }
        let Some(pending) = current.pending.remove(id.as_str()) else {
            return false;
        };
        pending.answer.send(Answer::Guide(outcome)).is_ok()
    }

    /// Ask the attached desktop to show the macOS permission guide (C5-44). Only an attachment
    /// that listed "permission_guide" gets the frame; it carries budgetMs and deadlineAtMs and
    /// follows the tab requests' send rules ([WriteGate]). A guide that may be open (see
    /// [GuideSend::open_id]) is remembered so [Self::close_permission_guide] can close it.
    pub async fn show_permission_guide(
        &self,
        permission: PermissionGuidePermission,
        target: PermissionGuideTarget,
        deadline: Instant,
    ) -> GuideSend {
        // Only a host that serves the guide (macOS, relay on; v1 cua.ts:48 gated on macOS too).
        if !self.serves()
            || !self
                .guide_platform
                .load(std::sync::atomic::Ordering::SeqCst)
        {
            return GuideSend::Unavailable;
        }
        let mut minted = None;
        let queued = self
            .queue_and_wait(
                deadline,
                None,
                None,
                Kind::Guide,
                |_, current| current.is_some_and(|c| !c.guide).then_some(()),
                |id, seq| {
                    minted = Some((id.as_str().to_owned(), seq));
                    HostFrame::ShowPermissionGuide {
                        id,
                        budget_ms: 0,
                        deadline_at_ms: 0,
                        permission,
                        target,
                    }
                },
            )
            .await;
        let seq = minted.as_ref().map(|(_, seq)| *seq);
        let sent = match (queued, minted.map(|(id, _)| id)) {
            (Err(()), _) | (Ok(Queued::Unavailable), _) | (_, None) => GuideSend::Unavailable,
            (Ok(Queued::NotSent | Queued::Answer(Answer::NotSent)), _) => GuideSend::NotSent,
            (Ok(Queued::Answer(Answer::Guide(outcome))), Some(id)) => {
                GuideSend::Answered { id, outcome }
            }
            // A tab answer never settles a guide (guide_reply checks the kind).
            (Ok(Queued::NoAnswer | Queued::Answer(Answer::Outcome(_))), Some(id)) => {
                GuideSend::NoAnswer { id }
            }
        };
        if let (Some(id), Some(seq)) = (sent.open_id(), seq) {
            let mut state = self.state.lock().unwrap();
            let mut failed = false;
            if let Some(current) = state.current.as_mut().filter(|a| a.seq == seq) {
                current.open_guides.push_back(id.to_owned());
                // Past the bound the oldest is closed, never just forgotten.
                while current.open_guides.len() > GUIDES_KEPT {
                    if let Some(oldest) = current.open_guides.pop_front()
                        && !self.queue_close(current, &oldest)
                    {
                        failed = true;
                        break;
                    }
                }
            }
            if failed {
                drop(state.current.take());
                self.unknown_owners(&mut state);
                drop(state);
                self.changed();
            }
        }
        sent
    }

    /// Close a guide [Self::show_permission_guide] may have opened (ClosePermissionGuide; no
    /// answer). Sent only to the attachment that showed it and only once; a guide whose
    /// attachment is gone, or an id it never showed, sends nothing.
    pub fn close_permission_guide(&self, id: &str) {
        let mut state = self.state.lock().unwrap();
        let Some(current) = state.current.as_mut() else {
            return;
        };
        let Some(at) = current.open_guides.iter().position(|open| open == id) else {
            return;
        };
        current.open_guides.remove(at);
        if !self.queue_close(current, id) {
            drop(state.current.take());
            self.unknown_owners(&mut state);
            drop(state);
            self.changed();
        }
    }

    /// Queues one ClosePermissionGuide for the attachment (called under the state lock).
    fn queue_close(&self, current: &Attachment, id: &str) -> bool {
        let Some(id) = ScreenRelayRequestId::new(id.to_owned()) else {
            return true;
        };
        let gate = WriteGate {
            state: Arc::downgrade(&self.state),
            seq: current.seq,
            id: None,
        };
        (current.sink)(HostFrame::ClosePermissionGuide { id }, gate)
    }

    /// Queue one request frame for the attached desktop and wait for its answer until
    /// deadline. refuse runs under the lock that admits the send and may refuse it before
    /// anything is queued (Err). make builds the frame from the minted id; the gate stamps its
    /// budget when the writer admits it.
    #[allow(clippy::too_many_arguments)]
    async fn queue_and_wait<E>(
        &self,
        deadline: Instant,
        tab: Option<ScreenTabRef>,
        receipt_for: Option<String>,
        kind: Kind,
        refuse: impl FnOnce(&State, Option<&Attachment>) -> Option<E>,
        make: impl FnOnce(ScreenRelayRequestId, u64) -> HostFrame,
    ) -> Result<Queued, E> {
        let (mut answer, guard) = {
            let mut state = self.state.lock().unwrap();
            if let Some(refused) = refuse(&state, state.current.as_ref()) {
                return Err(refused);
            }
            if Instant::now() >= deadline {
                return Ok(Queued::NotSent);
            }
            let Some(current) = state.current.as_mut() else {
                return Ok(Queued::Unavailable);
            };
            if current.next_request >= SEQ_MAX {
                return Ok(Queued::Unavailable);
            }
            current.next_request += 1;
            let Some(id) = ScreenRelayRequestId::new(format!(
                "{}.host{}-{}:{}",
                current.epoch.as_str(),
                self.start,
                current.seq,
                current.next_request
            )) else {
                return Ok(Queued::Unavailable);
            };
            let (tx, rx) = oneshot::channel();
            current.pending.insert(
                id.as_str().to_owned(),
                Pending {
                    kind,
                    answer: tx,
                    deadline,
                    written: false,
                    tab,
                    receipt_for: receipt_for.unwrap_or_else(|| id.as_str().to_owned()),
                },
            );
            let gate = WriteGate {
                state: Arc::downgrade(&self.state),
                seq: current.seq,
                id: Some(id.as_str().to_owned()),
            };
            let key = id.as_str().to_owned();
            if !(current.sink)(make(id, current.seq), gate) {
                // The connection is gone before the frame was queued: nothing was sent.
                current.pending.remove(&key);
                // Settled under the lock, like a replacement.
                drop(state.current.take());
                self.unknown_owners(&mut state);
                drop(state);
                self.changed();
                return Ok(Queued::Unavailable);
            }
            let guard = PendingGuard {
                relay: self,
                seq: current.seq,
                id: key,
            };
            (rx, guard)
        };
        let settled: Result<Answer, ()> = match tokio::time::timeout_at(deadline, &mut answer).await
        {
            Ok(answered) => answered.map_err(|_| ()),
            // Deadline: take the request off the attachment. If it was already gone, whoever
            // removed it (a replacement, the gate, a reply) settled it under the same lock.
            Err(_) => match guard.take() {
                Some(false) => return Ok(Queued::NotSent),
                Some(true) => return Ok(Queued::NoAnswer),
                None => answer.try_recv().map_err(|_| ()),
            },
        };
        Ok(match settled {
            Ok(answer) => Queued::Answer(answer),
            // Replaced or closed after it was written.
            Err(()) => Queued::NoAnswer,
        })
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
        self.event_with_controller(seq, thread_key, tab_ref, kind, reset, None)
    }

    pub fn event_with_controller(
        &self,
        seq: u64,
        thread_key: &ScreenRelayThreadKey,
        tab_ref: &ScreenTabRef,
        kind: &ScreenTabEventKind,
        reset: Option<&ScreenTabReset>,
        controller: Option<&ScreenTabController>,
    ) -> bool {
        self.event_with_metadata(seq, thread_key, tab_ref, kind, reset, controller, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn event_with_metadata(
        &self,
        seq: u64,
        thread_key: &ScreenRelayThreadKey,
        tab_ref: &ScreenTabRef,
        kind: &ScreenTabEventKind,
        reset: Option<&ScreenTabReset>,
        controller: Option<&ScreenTabController>,
        metadata: Option<(&str, &str)>,
    ) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.current.as_ref().is_none_or(|a| a.seq != seq)
            || tab_ref.thread_id.as_str() != thread_key.as_str()
        {
            return false;
        }
        if matches!(kind, ScreenTabEventKind::State) {
            // Closed generations and stale events must not resurrect an owner after its
            // closing record was removed from the live owner table.
            if state.refusal(tab_ref).is_some() {
                return true;
            }
            state.learn(tab_ref, matches!(reset, Some(ScreenTabReset::Closed)));
            let closed = matches!(reset, Some(ScreenTabReset::Closed));
            let owner = match controller {
                Some(ScreenTabController::Agent) if !closed => BrowserTabOwner::Agent,
                Some(ScreenTabController::Human) if !closed => BrowserTabOwner::Person,
                _ => BrowserTabOwner::Indeterminate,
            };
            self.publish_owner(
                &mut state,
                tab_ref.clone(),
                owner,
                closed,
                controller,
                metadata,
            );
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
        self.serves()
    }

    fn thread_key(&self, thread: &ThreadId) -> Option<ScreenRelayThreadKey> {
        let environment = self.environment.get()?;
        ScreenRelayThreadKey::new(format!("{environment}:{}", thread.as_str()))
    }

    fn favicon_hash_for_tab(&self, thread: &ThreadId, tab_id: &str, url: &str) -> Option<String> {
        let origin = super::supervisor::safe_http_origin(url)?;
        let thread_key = self.thread_key(thread)?;
        let map = self.tab_favicons.lock().unwrap_or_else(|e| e.into_inner());
        let (stored_origin, hash) =
            map.get(&(thread_key.as_str().to_owned(), tab_id.to_owned()))?;
        (stored_origin == &origin).then(|| hash.clone())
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
        let receipt_for = match &request {
            ScreenTabRequest::Receipt { request_id } => Some(request_id.as_str().to_owned()),
            _ => None,
        };
        // Track 6A-2: the policy this frame carries; a restrictive one never goes to a desktop that cannot enforce
        // it (closing a tab stays allowed, so an old desktop's agent tabs can still be torn down).
        let policy = self.browser_policy();
        let unsupported =
            policy.is_restrictive() && !matches!(request, ScreenTabRequest::Close { .. });
        let queued = self
            .queue_and_wait(
                deadline,
                tab.clone(),
                receipt_for,
                Kind::Tab,
                // Checked under the lock that admits the send: an event that lands meanwhile is
                // seen either here or not at all before this request is queued.
                |state, current| {
                    if unsupported && current.is_some_and(|a| !a.blocked_hosts) {
                        return Some(refused(ScreenTabRefusalReason::BlockedHostsUnsupported));
                    }
                    tab.as_ref().and_then(|t| state.refusal(t)).map(refused)
                },
                |id, _| HostFrame::ScreenTabRequest {
                    id,
                    thread_key,
                    // Stamped by the gate when the writer admits the frame.
                    budget_ms: 0,
                    deadline_at_ms: 0,
                    request,
                    browser_policy: policy,
                },
            )
            .await;
        match queued {
            Err(refused) => refused,
            Ok(Queued::Answer(Answer::Outcome(outcome))) => TabSend::Answered(outcome),
            Ok(Queued::Answer(Answer::NotSent) | Queued::NotSent) => TabSend::NotSent,
            Ok(Queued::Unavailable) => TabSend::Unavailable,
            // A guide answer never settles a tab request (reply checks the kind).
            Ok(Queued::NoAnswer | Queued::Answer(Answer::Guide(_))) => TabSend::NoAnswer,
        }
    }
}

/// A scripted desktop attached to a relay, for P3-S tests. Not used by production code.
#[cfg(any(test, feature = "test-support"))]
pub mod fake {
    use super::*;

    type Answer = dyn Fn(&ScreenTabRequest) -> Option<ScreenTabOutcome> + Send + Sync;

    /// Records every request the relay sends and answers each with the script's outcome (None:
    /// never answers).
    pub struct FakeDesktop {
        pub seq: u64,
        pub sent: Arc<Mutex<Vec<(String, String, ScreenTabRequest)>>>,
    }

    pub const EPOCH: &str = "0123456789abcdef0123456789abcdef";

    impl FakeDesktop {
        pub fn attach(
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
                let (log, answer, weak, seq) = (
                    log.clone(),
                    answer.clone(),
                    weak.clone(),
                    seq_for_sink.clone(),
                );
                tokio::spawn(async move {
                    let mut frame = frame;
                    if gate.admit(&mut frame).is_none() {
                        return;
                    }
                    let HostFrame::ScreenTabRequest {
                        id,
                        thread_key,
                        request,
                        budget_ms,
                        deadline_at_ms,
                        ..
                    } = frame
                    else {
                        return;
                    };
                    assert!(
                        budget_ms >= 1 && deadline_at_ms > 0,
                        "the gate stamps the budget"
                    );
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

        pub fn requests(&self) -> Vec<(String, String, ScreenTabRequest)> {
            self.sent.lock().unwrap().clone()
        }
    }

    pub fn tab(thread_key: &str, tab_id: &str, generation: u64) -> ScreenTabRef {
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

    fn owner_for_test(relay: &TabRelay, thread: &ThreadId) -> Option<(String, u64)> {
        relay
            .watch_owners(thread)
            .0
            .first()
            .map(|entry| (entry.owner.as_str().to_owned(), entry.sequence))
    }

    fn report_owner_for_test(
        relay: &TabRelay,
        seq: u64,
        key: &ScreenRelayThreadKey,
        tab: &ScreenTabRef,
        owner: ScreenTabController,
    ) -> bool {
        relay.event_with_controller(
            seq,
            key,
            tab,
            &ScreenTabEventKind::State,
            None,
            Some(&owner),
        )
    }

    #[test]
    fn ownership_changes_are_sequenced_and_detach_is_unknown() {
        let relay = relay();
        let (seq, _) = holding(&relay);
        let key = ScreenRelayThreadKey::new("env:t".to_owned()).unwrap();
        let tab_ref = tab("env:t", "tab", 1);
        assert!(report_owner_for_test(
            &relay,
            seq,
            &key,
            &tab_ref,
            ScreenTabController::Agent
        ));
        let first = owner_for_test(&relay, &ThreadId::new("t")).expect("tab owner is replayable");
        assert_eq!(first.0, "agent");
        let (_, mut changes) = relay.watch_owners(&ThreadId::new("t"));
        assert!(report_owner_for_test(
            &relay,
            seq,
            &key,
            &tab_ref,
            ScreenTabController::Human
        ));
        let human = changes.try_recv().unwrap();
        assert_eq!(human.owner, BrowserTabOwner::Person);
        assert!(human.sequence > first.1);
        assert!(report_owner_for_test(
            &relay,
            seq,
            &key,
            &tab_ref,
            ScreenTabController::Human
        ));
        let repeated_human = changes.try_recv().unwrap();
        assert!(repeated_human.sequence > human.sequence);
        let next_tab = tab("env:t", "tab", 2);
        assert!(report_owner_for_test(
            &relay,
            seq,
            &key,
            &next_tab,
            ScreenTabController::Agent
        ));
        let next = changes.try_recv().unwrap();
        assert!(next.sequence > repeated_human.sequence);
        assert_eq!(next.tab_ref.generation, 2);
        assert!(report_owner_for_test(
            &relay,
            seq,
            &key,
            &tab_ref,
            ScreenTabController::Human
        ));
        assert!(
            changes.try_recv().is_err(),
            "stale generations cannot overwrite the owner"
        );
        relay.detach(seq);
        let detached =
            owner_for_test(&relay, &ThreadId::new("t")).expect("detached tab remains unknown");
        assert_eq!(detached.0, "unknown");
        assert!(detached.1 > next.sequence);
        let (new_seq, _) = holding(&relay);
        assert!(relay.event_with_controller(
            new_seq,
            &key,
            &next_tab,
            &ScreenTabEventKind::State,
            Some(&ScreenTabReset::Closed),
            Some(&ScreenTabController::Human)
        ));
        let closed = changes.try_recv().unwrap(); // detach's unknown
        assert_eq!(closed.owner, BrowserTabOwner::Indeterminate);
        let closed = changes.try_recv().unwrap();
        assert!(closed.closed && closed.sequence > detached.1);
        assert!(relay.watch_owners(&ThreadId::new("t")).0.is_empty());
    }

    #[test]
    fn changing_between_unknown_controller_values_advances_the_owner_sequence() {
        let relay = relay();
        let (seq, _) = holding(&relay);
        let key = ScreenRelayThreadKey::new("env:t").unwrap();
        let tab_ref = tab("env:t", "tab", 1);
        assert!(report_owner_for_test(
            &relay,
            seq,
            &key,
            &tab_ref,
            ScreenTabController::Nobody
        ));
        let first = relay.watch_owners(&ThreadId::new("t")).0[0].sequence;
        assert!(report_owner_for_test(
            &relay,
            seq,
            &key,
            &tab_ref,
            ScreenTabController::Unknown("future".into())
        ));
        let second = relay.watch_owners(&ThreadId::new("t")).0[0].sequence;
        assert!(
            second > first,
            "controller changes must advance even when both map to unknown"
        );
    }

    #[test]
    fn repeated_human_reports_advance_and_missing_controller_is_unknown() {
        let relay = relay();
        let (seq, _) = holding(&relay);
        let key = ScreenRelayThreadKey::new("env:t").unwrap();
        let tab_ref = tab("env:t", "tab", 1);
        assert!(report_owner_for_test(
            &relay,
            seq,
            &key,
            &tab_ref,
            ScreenTabController::Human
        ));
        let (first, mut changes) = relay.watch_owners(&ThreadId::new("t"));
        assert!(report_owner_for_test(
            &relay,
            seq,
            &key,
            &tab_ref,
            ScreenTabController::Human
        ));
        let second = changes.try_recv().expect("the second episode is streamed");
        assert!(second.sequence > first[0].sequence);
        assert!(relay.event_with_controller(
            seq,
            &key,
            &tab_ref,
            &ScreenTabEventKind::State,
            None,
            None
        ));
        let unknown = changes.try_recv().expect("missing controller fails closed");
        assert!(unknown.sequence > second.sequence);
        assert_eq!(
            relay.watch_owners(&ThreadId::new("t")).0[0].owner,
            BrowserTabOwner::Indeterminate
        );
    }

    #[test]
    fn controllerless_new_generation_is_unknown_and_old_events_cannot_restore_it() {
        let relay = relay();
        let (seq, _) = holding(&relay);
        let key = ScreenRelayThreadKey::new("env:t").unwrap();
        let first = tab("env:t", "tab", 1);
        assert!(report_owner_for_test(
            &relay,
            seq,
            &key,
            &first,
            ScreenTabController::Agent
        ));
        let second = tab("env:t", "tab", 2);
        assert!(relay.event_with_controller(
            seq,
            &key,
            &second,
            &ScreenTabEventKind::State,
            None,
            None
        ));
        let owner = relay.watch_owners(&ThreadId::new("t")).0.remove(0);
        assert_eq!(owner.owner, BrowserTabOwner::Indeterminate);
        assert_eq!(owner.tab_ref.generation, 2);
        assert!(report_owner_for_test(
            &relay,
            seq,
            &key,
            &first,
            ScreenTabController::Human
        ));
        assert_eq!(
            relay.watch_owners(&ThreadId::new("t")).0[0].owner,
            BrowserTabOwner::Indeterminate
        );
    }

    #[test]
    fn owner_epoch_stays_stable_across_attachments_and_changes_for_a_new_host() {
        let relay = relay();
        let epoch = relay.owner_epoch().to_owned();
        let (first, _) = holding(&relay);
        relay.detach(first);
        let (_second, _) = holding(&relay);
        assert_eq!(relay.owner_epoch(), epoch);
        assert_ne!(
            TabRelay::with_credential(new_credential()).owner_epoch(),
            epoch
        );
    }

    #[tokio::test]
    async fn a_failed_sink_fences_owners_before_reattachment() {
        let relay = relay();
        let seq = relay.attach(
            ScreenRelayEpoch::new(EPOCH).unwrap(),
            Arc::new(|_, _| false),
        );
        let key = ScreenRelayThreadKey::new("env:t").unwrap();
        let tab_ref = tab("env:t", "tab", 1);
        assert!(report_owner_for_test(
            &relay,
            seq,
            &key,
            &tab_ref,
            ScreenTabController::Agent
        ));
        let (_, mut changes) = relay.watch_owners(&ThreadId::new("t"));
        assert!(matches!(
            relay.send(&ThreadId::new("t"), open(), soon()).await,
            TabSend::Unavailable
        ));
        let replay = relay.watch_owners(&ThreadId::new("t")).0;
        assert_eq!(replay[0].owner, BrowserTabOwner::Indeterminate);
        assert_eq!(
            changes.try_recv().unwrap().owner,
            BrowserTabOwner::Indeterminate
        );
        relay.detach(seq);
        let (_next, _) = holding(&relay);
        assert_eq!(
            relay.watch_owners(&ThreadId::new("t")).0[0].owner,
            BrowserTabOwner::Indeterminate
        );
    }

    #[tokio::test]
    async fn failed_cancel_sink_fences_owners() {
        let relay = relay();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let sent = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = sent.clone();
        let seq = relay.attach(
            ScreenRelayEpoch::new(EPOCH).unwrap(),
            Arc::new(move |frame, gate| {
                if count.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                    tx.send((frame, gate)).is_ok()
                } else {
                    false
                }
            }),
        );
        let key = ScreenRelayThreadKey::new("env:t").unwrap();
        let tab_ref = tab("env:t", "tab", 1);
        assert!(report_owner_for_test(
            &relay,
            seq,
            &key,
            &tab_ref,
            ScreenTabController::Agent
        ));
        let task = {
            let relay = relay.clone();
            tokio::spawn(async move { relay.send(&ThreadId::new("t"), open(), soon()).await })
        };
        let (mut frame, gate) = rx.recv().await.unwrap();
        assert!(gate.admit(&mut frame).is_some());
        task.abort();
        let _ = task.await;
        assert_eq!(
            relay.watch_owners(&ThreadId::new("t")).0[0].owner,
            BrowserTabOwner::Indeterminate
        );
    }

    #[test]
    fn failed_guide_close_sink_fences_owners() {
        let relay = relay();
        let seq = relay.attach(
            ScreenRelayEpoch::new(EPOCH).unwrap(),
            Arc::new(|_, _| false),
        );
        let key = ScreenRelayThreadKey::new("env:t").unwrap();
        let tab_ref = tab("env:t", "tab", 1);
        assert!(report_owner_for_test(
            &relay,
            seq,
            &key,
            &tab_ref,
            ScreenTabController::Agent
        ));
        let guide_id = format!("{EPOCH}.host0123456789abcdef-1:1");
        relay
            .state
            .lock()
            .unwrap()
            .current
            .as_mut()
            .unwrap()
            .open_guides
            .push_back(guide_id.clone());
        relay.close_permission_guide(&guide_id);
        assert_eq!(
            relay.watch_owners(&ThreadId::new("t")).0[0].owner,
            BrowserTabOwner::Indeterminate
        );
    }

    #[test]
    fn closed_tabs_do_not_exhaust_the_live_owner_capacity() {
        let relay = relay();
        let (seq, _) = holding(&relay);
        let key = ScreenRelayThreadKey::new("env:t").unwrap();
        for index in 0..=TABS_KEPT {
            let tab_ref = tab("env:t", &format!("tab-{index}"), 1);
            assert!(report_owner_for_test(
                &relay,
                seq,
                &key,
                &tab_ref,
                ScreenTabController::Agent
            ));
            assert!(relay.event_with_controller(
                seq,
                &key,
                &tab_ref,
                &ScreenTabEventKind::State,
                Some(&ScreenTabReset::Closed),
                Some(&ScreenTabController::Agent)
            ));
        }
        let new_tab = tab("env:t", "new-tab", 1);
        assert!(report_owner_for_test(
            &relay,
            seq,
            &key,
            &new_tab,
            ScreenTabController::Agent
        ));
        let live = relay.watch_owners(&ThreadId::new("t")).0;
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].owner, BrowserTabOwner::Agent);
    }

    #[test]
    fn closed_generation_cannot_be_resurrected_and_live_overflow_fences() {
        let relay = relay();
        let (seq, _) = holding(&relay);
        let key = ScreenRelayThreadKey::new("env:t").unwrap();
        let closed = tab("env:t", "closed", 1);
        assert!(report_owner_for_test(
            &relay,
            seq,
            &key,
            &closed,
            ScreenTabController::Agent
        ));
        assert!(relay.event_with_controller(
            seq,
            &key,
            &closed,
            &ScreenTabEventKind::State,
            Some(&ScreenTabReset::Closed),
            Some(&ScreenTabController::Agent)
        ));
        assert!(report_owner_for_test(
            &relay,
            seq,
            &key,
            &closed,
            ScreenTabController::Agent
        ));
        assert!(relay.watch_owners(&ThreadId::new("t")).0.is_empty());
        for index in 0..=TABS_KEPT {
            let tab_ref = tab("env:t", &format!("live-{index}"), 1);
            assert!(report_owner_for_test(
                &relay,
                seq,
                &key,
                &tab_ref,
                ScreenTabController::Agent
            ));
        }
        let live = relay.watch_owners(&ThreadId::new("t")).0;
        assert!(!live.is_empty());
        assert!(
            live.iter()
                .all(|entry| entry.owner == BrowserTabOwner::Indeterminate)
        );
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
                json!({"version":2,"relayCredential":null}),
                Err(AttachRefusal::NotAuthorized),
            ),
            (
                json!({"version":2,"relayCredential":"short"}),
                Err(AttachRefusal::NotAuthorized),
            ),
            (
                json!({"version":2,"relayCredential":wrong}),
                Err(AttachRefusal::NotAuthorized),
            ),
            (
                json!({"version":256,"relayCredential":wrong}),
                Err(AttachRefusal::NotAuthorized),
            ),
            (
                json!({"version":1,"relayCredential":right}),
                Err(AttachRefusal::VersionUnsupported),
            ),
            (
                json!({"version":"2","relayCredential":right}),
                Err(AttachRefusal::VersionUnsupported),
            ),
            (
                json!({"relayCredential":right}),
                Err(AttachRefusal::VersionUnsupported),
            ),
            (json!({"version":2,"relayCredential":right}), Ok(())),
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
                (
                    format!("{EPOCH}.host{}-{}:1", relay.start, desktop.seq),
                    "env:t".to_owned()
                ),
                (
                    format!("{EPOCH}.host{}-{}:2", relay.start, desktop.seq),
                    "env:t".to_owned()
                ),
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
        assert!(new.requests()[0].0.contains(&format!("-{}:1", new.seq)));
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
            interactive_only: None,
            full_page: None,
            scope: None,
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
        // Review r1 P2 (df50d014): a close receipt only says the renderer was asked; the tab
        // counts as closed when the desktop's closed event says so, not before.
        let close = ScreenTabRequest::Close {
            tab_ref: tab("env:t", "b", 1),
        };
        assert!(relay.send(&thread, close, soon()).await.is_answered_ok());
        assert!(
            relay
                .send(&thread, observe(tab("env:t", "b", 1)), soon())
                .await
                .is_answered_ok()
        );
        assert!(relay.event(
            desktop.seq,
            &key,
            &tab("env:t", "b", 1),
            &ScreenTabEventKind::State,
            Some(&ScreenTabReset::Closed)
        ));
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
            3,
            "only the allowed requests left"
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
    type Held = Arc<Mutex<Vec<(HostFrame, WriteGate)>>>;

    /// What the socket writer does: pass the gate (stamping budgetMs); the deadline if admitted.
    fn admit((mut frame, gate): (HostFrame, WriteGate)) -> Option<(Instant, u32)> {
        let deadline = gate.admit(&mut frame)?;
        let HostFrame::ScreenTabRequest { budget_ms, .. } = frame else {
            unreachable!()
        };
        Some((deadline, budget_ms))
    }

    fn holding(relay: &Arc<TabRelay>) -> (u64, Held) {
        let gates: Held = Arc::default();
        let held = gates.clone();
        let seq = relay.attach(
            ScreenRelayEpoch::new(EPOCH).unwrap(),
            Arc::new(move |frame, gate| {
                held.lock().unwrap().push((frame, gate));
                true
            }),
        );
        (seq, gates)
    }

    fn holding_guide(relay: &Arc<TabRelay>, guide: bool) -> (u64, Held) {
        let gates: Held = Arc::default();
        let held = gates.clone();
        let seq = relay.attach_with(
            ScreenRelayEpoch::new(EPOCH).unwrap(),
            Arc::new(move |frame, gate| {
                held.lock().unwrap().push((frame, gate));
                true
            }),
            guide,
        );
        (seq, gates)
    }

    // ---- Track 6A-2: the agent browser policy on the desktop relay ----

    fn browser_policy(
        generation: u64,
        agent_access: bool,
        hosts: &[&str],
    ) -> goat2_contracts::screen_relay::ScreenBrowserPolicy {
        goat2_contracts::screen_relay::ScreenBrowserPolicy {
            generation,
            agent_access,
            blocked_browser_hosts: hosts.iter().map(|h| (*h).to_owned()).collect(),
        }
    }

    fn holding_caps(relay: &Arc<TabRelay>, blocked_hosts: bool) -> (u64, Held) {
        let gates: Held = Arc::default();
        let held = gates.clone();
        let seq = relay.attach_with_caps(
            ScreenRelayEpoch::new(EPOCH).unwrap(),
            Arc::new(move |frame, gate| {
                held.lock().unwrap().push((frame, gate));
                true
            }),
            false,
            blocked_hosts,
        );
        (seq, gates)
    }

    fn sent_policies(held: &Held) -> Vec<goat2_contracts::screen_relay::ScreenBrowserPolicy> {
        held.lock()
            .unwrap()
            .iter()
            .filter_map(|(frame, _)| match frame {
                HostFrame::ScreenBrowserPolicy { policy } => Some(policy.clone()),
                HostFrame::ScreenTabRequest { browser_policy, .. } => Some(browser_policy.clone()),
                _ => None,
            })
            .collect()
    }

    /// A desktop that did not list "blocked_browser_hosts" never gets a request under a restrictive policy (nothing
    /// written), except Close, so the host can still tear its agent tabs down; set_browser_policy reports it.
    #[tokio::test]
    async fn a_restrictive_policy_never_reaches_a_desktop_that_cannot_enforce_it() {
        let relay = relay();
        let (_, held) = holding_caps(&relay, false);
        assert!(!relay.set_browser_policy(browser_policy(1, true, &["example.com"])));
        match relay.send(&ThreadId::new("t"), open(), soon()).await {
            TabSend::Answered(ScreenTabOutcome::Refused { reason, .. }) => {
                assert_eq!(reason, ScreenTabRefusalReason::BlockedHostsUnsupported)
            }
            other => panic!("{other:?}"),
        }
        assert!(held.lock().unwrap().is_empty(), "nothing was written");
        let close = ScreenTabRequest::Close {
            tab_ref: tab("env:t", "tab", 1),
        };
        let relay2 = relay.clone();
        let pending = tokio::spawn(async move {
            relay2
                .send(
                    &ThreadId::new("t"),
                    close,
                    Instant::now() + Duration::from_millis(200),
                )
                .await
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            matches!(
                held.lock().unwrap().first(),
                Some((
                    HostFrame::ScreenTabRequest {
                        request: ScreenTabRequest::Close { .. },
                        ..
                    },
                    _
                ))
            ),
            "Close is still written so the tab can be torn down"
        );
        drop(pending.await);
        assert!(
            relay.set_browser_policy(browser_policy(2, true, &[])),
            "a permissive policy needs no teardown"
        );
    }

    /// A capable desktop gets the current policy on attach, every change at once, and the same policy on each
    /// request frame (cleanup ones included).
    #[tokio::test]
    async fn a_capable_desktop_gets_the_policy_on_attach_on_change_and_on_every_request() {
        let relay = relay();
        relay.set_browser_policy(browser_policy(3, true, &["example.com"]));
        let (_, held) = holding_caps(&relay, true);
        assert_eq!(
            sent_policies(&held),
            vec![browser_policy(3, true, &["example.com"])]
        );
        assert!(relay.set_browser_policy(browser_policy(4, false, &["example.com"])));
        let relay2 = relay.clone();
        let pending = tokio::spawn(async move {
            relay2
                .send(
                    &ThreadId::new("t"),
                    open(),
                    Instant::now() + Duration::from_millis(200),
                )
                .await
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(
            sent_policies(&held),
            vec![
                browser_policy(3, true, &["example.com"]),
                browser_policy(4, false, &["example.com"]),
                browser_policy(4, false, &["example.com"]),
            ]
        );
        drop(pending.await);
    }

    fn guide_target() -> PermissionGuideTarget {
        PermissionGuideTarget {
            bundle_path: goat2_contracts::screen_relay::PermissionGuideBundlePath::new(
                "/Applications/GOAT 2 (Dev).app/Contents/Helpers/GOAT 2 Computer Use (Dev).app"
                    .to_owned(),
            )
            .unwrap(),
            name: goat2_contracts::screen_relay::PermissionGuideName::new(
                "GOAT 2 Computer Use (Dev)".to_owned(),
            )
            .unwrap(),
        }
    }

    fn show(relay: &Arc<TabRelay>, deadline: Instant) -> tokio::task::JoinHandle<GuideSend> {
        let relay = relay.clone();
        tokio::spawn(async move {
            relay
                .show_permission_guide(
                    PermissionGuidePermission::Accessibility,
                    guide_target(),
                    deadline,
                )
                .await
        })
    }

    /// Waits (bounded) until the relay has queued n frames.
    async fn queued(gates: &Held, n: usize) {
        for _ in 0..500 {
            if gates.lock().unwrap().len() >= n {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the relay never queued {n} frames");
    }

    /// C5-44: a guide goes only to an attachment that listed "permission_guide"; without one
    /// nothing is queued.
    #[tokio::test]
    async fn a_guide_is_sent_only_to_a_desktop_that_listed_the_capability() {
        let relay = relay();
        // Not a guide platform (review P2): nothing even for a capable desktop.
        relay
            .guide_platform
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let (capable, gates) = holding_guide(&relay, true);
        assert!(matches!(
            show(&relay, soon()).await.unwrap(),
            GuideSend::Unavailable
        ));
        assert!(
            gates.lock().unwrap().is_empty(),
            "nothing queued off a guide platform"
        );
        relay.detach(capable);
        relay.serve_for_tests();
        assert!(matches!(
            show(&relay, soon()).await.unwrap(),
            GuideSend::Unavailable
        ));
        let (_, gates) = holding_guide(&relay, false);
        assert!(matches!(
            show(&relay, soon()).await.unwrap(),
            GuideSend::Unavailable
        ));
        assert!(gates.lock().unwrap().is_empty(), "nothing queued");
    }

    /// A shown guide: the gate stamps its budget like a tab request, the answer settles it, and
    /// it closes once, on the attachment that showed it.
    #[tokio::test]
    async fn a_shown_guide_is_stamped_answered_and_closed_once() {
        let relay = relay();
        relay.serve_for_tests();
        let (seq, gates) = holding_guide(&relay, true);
        let shown = show(&relay, soon());
        queued(&gates, 1).await;
        let (mut frame, gate) = gates.lock().unwrap().remove(0);
        assert!(gate.admit(&mut frame).is_some());
        let HostFrame::ShowPermissionGuide {
            id,
            budget_ms,
            deadline_at_ms,
            permission,
            ..
        } = frame
        else {
            panic!("{frame:?}")
        };
        assert!(
            budget_ms >= 1 && deadline_at_ms > 0,
            "the gate stamps the budget"
        );
        assert_eq!(permission, PermissionGuidePermission::Accessibility);
        // A tab answer cannot settle a guide.
        assert!(!relay.reply(seq, &id, ok()));
        assert!(relay.guide_reply(seq, &id, PermissionGuideOutcome::Shown {}));
        let sent = shown.await.unwrap();
        assert_eq!(sent.open_id(), Some(id.as_str()));
        relay.close_permission_guide(id.as_str());
        relay.close_permission_guide(id.as_str());
        let closes: Vec<_> = gates.lock().unwrap().drain(..).collect();
        assert_eq!(closes.len(), 1, "closed once");
        let (mut frame, gate) = closes.into_iter().next().unwrap();
        assert!(gate.admit(&mut frame).is_some());
        assert!(matches!(frame, HostFrame::ClosePermissionGuide { id: closed } if closed == id));
    }

    /// Refused proves nothing was shown: nothing to close. Written but unanswered may be open:
    /// it is closed like a shown one. A close after the attachment was replaced sends nothing.
    #[tokio::test]
    async fn refused_guides_are_not_closed_and_unanswered_ones_are() {
        let relay = relay();
        relay.serve_for_tests();
        let (seq, gates) = holding_guide(&relay, true);
        let refused = show(&relay, soon());
        queued(&gates, 1).await;
        let (mut frame, gate) = gates.lock().unwrap().remove(0);
        gate.admit(&mut frame).unwrap();
        let HostFrame::ShowPermissionGuide { id, .. } = frame else {
            unreachable!()
        };
        relay.guide_reply(
            seq,
            &id,
            PermissionGuideOutcome::Refused {
                reason: goat2_contracts::screen_relay::PermissionGuideRefusalReason::NotAuthorized,
                nothing_sent: goat2_contracts::screen_relay::NothingSent,
            },
        );
        assert_eq!(refused.await.unwrap().open_id(), None);
        relay.close_permission_guide(id.as_str());
        assert!(gates.lock().unwrap().is_empty(), "nothing to close");

        let unanswered = show(&relay, Instant::now() + Duration::from_secs(2));
        queued(&gates, 1).await;
        let (mut frame, gate) = gates.lock().unwrap().remove(0);
        gate.admit(&mut frame).unwrap();
        let HostFrame::ShowPermissionGuide { id, .. } = frame else {
            unreachable!()
        };
        let sent = unanswered.await.unwrap();
        assert!(matches!(&sent, GuideSend::NoAnswer { .. }), "{sent:?}");
        assert_eq!(sent.open_id(), Some(id.as_str()));
        // A late answer is dropped.
        assert!(!relay.guide_reply(seq, &id, PermissionGuideOutcome::Shown {}));

        let (_, replacement) = holding_guide(&relay, true);
        relay.close_permission_guide(id.as_str());
        assert!(
            replacement.lock().unwrap().is_empty(),
            "never closed on another attachment"
        );
    }

    /// host_status.computerUsePermissionGuide: only while the relay serves and the attached
    /// desktop listed "permission_guide".
    #[test]
    fn the_guide_is_advertised_only_with_a_capable_desktop_attached() {
        let relay = Arc::new(TabRelay::with_credential(new_credential()));
        relay.serve_for_tests();
        assert!(!relay.serves_permission_guide(), "no desktop");
        let (plain, _) = holding_guide(&relay, false);
        assert!(
            !relay.serves_permission_guide(),
            "a desktop without the capability"
        );
        relay.detach(plain);
        let (capable, _) = holding_guide(&relay, true);
        assert!(relay.serves_permission_guide());
        relay.detach(capable);
        assert!(!relay.serves_permission_guide(), "detached");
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
        assert!(admit(gate).is_none());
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
        assert!(admit(second).is_some());
        let _new = FakeDesktop::attach(&relay, |_| None);
        assert!(matches!(unwritten.await.unwrap(), TabSend::NotSent));
        assert!(matches!(written.await.unwrap(), TabSend::NoAnswer));
        assert!(admit(gates.lock().unwrap().pop().unwrap()).is_none());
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
        assert!(admit(gates.lock().unwrap().pop().unwrap()).is_none());
        let id = ScreenRelayRequestId::new(format!("{EPOCH}.host{}-{seq}:1", relay.start)).unwrap();
        assert!(!relay.reply(seq, &id, ok()));
    }

    /// P0-01.2 (GOAT 1 #1303): a stopped cell whose request was already written tells the
    /// desktop, once, not to start the rest of it; one never written sends nothing.
    #[tokio::test]
    async fn a_dropped_wait_on_a_written_request_sends_one_cancel() {
        let relay = relay();
        let (_seq, gates) = holding(&relay);
        let spawn = |relay: &Arc<TabRelay>| {
            let relay = relay.clone();
            tokio::spawn(async move { relay.send(&ThreadId::new("t"), open(), soon()).await })
        };
        let written = spawn(&relay);
        while gates.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
        let (mut frame, gate) = gates.lock().unwrap().pop().unwrap();
        let HostFrame::ScreenTabRequest { id, .. } = &frame else {
            unreachable!()
        };
        let written_id = id.clone();
        assert!(gate.admit(&mut frame).is_some(), "the request was written");
        written.abort();
        let _ = written.await;
        let unwritten = spawn(&relay);
        while gates.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
        unwritten.abort();
        let _ = unwritten.await;
        let mut held = gates.lock().unwrap();
        let cancels: Vec<usize> = held
            .iter()
            .enumerate()
            .filter(|(_, (frame, _))| matches!(frame, HostFrame::ScreenTabCancel { .. }))
            .map(|(at, _)| at)
            .collect();
        assert_eq!(cancels.len(), 1, "one cancel, for the written request only");
        let (mut cancel, gate) = held.remove(cancels[0]);
        let HostFrame::ScreenTabCancel { id } = &cancel else {
            unreachable!()
        };
        assert_eq!(id, &written_id);
        assert!(
            gate.admit(&mut cancel).is_some(),
            "the cancel goes to the attachment the request was written to"
        );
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
            interactive_only: None,
            full_page: None,
            scope: None,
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
        for frame in [json!({"version":2,"relayCredential":right}), json!({})] {
            assert_eq!(relay.check_attach(&frame), Err(AttachRefusal::Disabled));
        }
        assert!(!TabPort::enabled(&relay));
        assert_eq!(AttachRefusal::Disabled.reason(), "not_available");
    }

    /// The writer stamps budgetMs with the time the cell has left when it admits the frame.
    #[tokio::test]
    async fn the_gate_stamps_the_time_left_into_the_frame() {
        let relay = relay();
        let (_, gates) = holding(&relay);
        let deadline = Instant::now() + Duration::from_secs(5);
        let waiting = {
            let relay = relay.clone();
            tokio::spawn(async move { relay.send(&ThreadId::new("t"), open(), deadline).await })
        };
        while gates.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
        let (admitted_until, budget) = admit(gates.lock().unwrap().pop().unwrap()).unwrap();
        assert_eq!(admitted_until, deadline);
        assert!((4_000..=5_000).contains(&budget), "{budget}");
        waiting.abort();
    }

    /// Review r2 P2 (05a7a2cd): a page replaced while the request waited in the queue is refused
    /// at write admission; nothing is written.
    #[tokio::test]
    async fn a_tab_gone_stale_while_queued_is_refused_before_writing() {
        let relay = relay();
        let (seq, gates) = holding(&relay);
        let waiting = {
            let relay = relay.clone();
            tokio::spawn(async move {
                let observe = ScreenTabRequest::Observe {
                    tab_ref: tab("env:t", "a", 1),
                    limits: None,
                    interactive_only: None,
                    full_page: None,
                    scope: None,
                };
                relay.send(&ThreadId::new("t"), observe, soon()).await
            })
        };
        while gates.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
        let key = ScreenRelayThreadKey::new("env:t").unwrap();
        assert!(relay.event(
            seq,
            &key,
            &tab("env:t", "a", 2),
            &ScreenTabEventKind::State,
            Some(&ScreenTabReset::GuestReplaced)
        ));
        assert!(admit(gates.lock().unwrap().pop().unwrap()).is_none());
        assert!(matches!(
            waiting.await.unwrap(),
            TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::StaleGeneration,
                ..
            })
        ));
    }
    /// Review r1 P1 (df50d014): two host starts never produce the same request id for one
    /// desktop epoch, so a restarted host cannot get an earlier start's receipt back.
    #[tokio::test]
    async fn each_host_start_names_its_own_request_ids() {
        let (first, second) = (relay(), relay());
        let a = FakeDesktop::attach(&first, |_| Some(ok()));
        let b = FakeDesktop::attach(&second, |_| Some(ok()));
        first.send(&ThreadId::new("t"), open(), soon()).await;
        second.send(&ThreadId::new("t"), open(), soon()).await;
        let (id_a, id_b) = (a.requests()[0].0.clone(), b.requests()[0].0.clone());
        assert_ne!(id_a, id_b);
        assert!(
            id_a.ends_with("-1:1") && id_b.ends_with("-1:1"),
            "{id_a} {id_b}"
        );
        assert_ne!(first.start, second.start);
    }

    /// Review r1 P2 (df50d014): a receipt lookup's answer names the id it asked about and is
    /// kept; a receipt naming any other id becomes unknown.
    #[tokio::test]
    async fn a_receipt_lookup_keeps_the_receipt_it_asked_for() {
        use goat2_contracts::screen_relay::{ScreenTabReceipt, ScreenTabReceiptKind};
        let asked = format!("{EPOCH}.host0123456789abcdef-1:7");
        let answer = asked.clone();
        let relay = relay();
        let _desktop = FakeDesktop::attach(&relay, move |_| {
            Some(ScreenTabOutcome::Ok {
                tab_ref: None,
                value: None,
                truncated: false,
                receipt: Some(ScreenTabReceipt {
                    kind: ScreenTabReceiptKind::Dispatched,
                    request_id: ScreenRelayRequestId::new(answer.clone()).unwrap(),
                }),
            })
        });
        let lookup = ScreenTabRequest::Receipt {
            request_id: ScreenRelayRequestId::new(asked).unwrap(),
        };
        assert!(
            relay
                .send(&ThreadId::new("t"), lookup, soon())
                .await
                .is_answered_ok()
        );
        // The same receipt on a navigate (whose own id differs) is not this request's.
        assert!(matches!(
            relay.send(&ThreadId::new("t"), open(), soon()).await,
            TabSend::Answered(ScreenTabOutcome::Unknown { .. })
        ));
    }

    /// The gate stamps the absolute deadline on this machine's clock beside the budget.
    #[tokio::test]
    async fn the_gate_stamps_the_absolute_deadline() {
        let relay = relay();
        let (_, gates) = holding(&relay);
        let waiting = {
            let relay = relay.clone();
            tokio::spawn(async move {
                relay
                    .send(
                        &ThreadId::new("t"),
                        open(),
                        Instant::now() + Duration::from_secs(5),
                    )
                    .await
            })
        };
        while gates.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
        let (mut frame, gate) = gates.lock().unwrap().pop().unwrap();
        let wall = |at: std::time::SystemTime| {
            at.duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as u64
        };
        let before = wall(std::time::SystemTime::now());
        gate.admit(&mut frame).unwrap();
        let HostFrame::ScreenTabRequest {
            deadline_at_ms,
            budget_ms,
            ..
        } = frame
        else {
            unreachable!()
        };
        assert!(
            deadline_at_ms >= before + u64::from(budget_ms) - 5,
            "{deadline_at_ms} {before} {budget_ms}"
        );
        assert!(
            deadline_at_ms <= before + 5_100,
            "{deadline_at_ms} {before}"
        );
        waiting.abort();
    }

    /// Owner 2026-12-01: on by default on macOS (GOAT 2 Dev), GOAT2_SCREEN_RELAY=0 is the off
    /// switch, =1 turns it on elsewhere.
    #[test]
    fn the_relay_switch_defaults_on_for_macos_and_the_env_overrides() {
        for (value, macos, on) in [
            (None, true, true),
            (None, false, false),
            (Some("0"), true, false),
            (Some("1"), false, true),
            (Some("yes"), true, true),
            (Some("yes"), false, false),
        ] {
            assert_eq!(relay_switch(value, macos), on, "{value:?} {macos}");
        }
    }

    /// host_status.screenRelayReady follows the attachment: attach and detach wake the feed.
    #[test]
    fn attaching_and_detaching_wake_the_host_status_feed() {
        let relay = TabRelay::with_credential(new_credential());
        let woken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = woken.clone();
        relay.set_on_change(Box::new(move || {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }));
        let seq = relay.attach(ScreenRelayEpoch::new(EPOCH).unwrap(), Arc::new(|_, _| true));
        assert!(relay.is_attached());
        assert_eq!(woken.load(std::sync::atomic::Ordering::SeqCst), 1);
        relay.detach(seq);
        assert!(!relay.is_attached());
        assert_eq!(woken.load(std::sync::atomic::Ordering::SeqCst), 2);
        relay.detach(seq);
        assert_eq!(
            woken.load(std::sync::atomic::Ordering::SeqCst),
            2,
            "a stale detach changes nothing"
        );
    }

    #[tokio::test]
    async fn closed_or_stale_tab_is_refused_pre_send_for_click_and_screenshot() {
        use goat2_contracts::screen_relay::{ScreenRelaySelector, ScreenTabTarget};
        let relay = relay();
        let desktop = FakeDesktop::attach(&relay, |_| Some(ok()));
        let key = ScreenRelayThreadKey::new("env:t").unwrap();
        // Record generation 2 (open) then closed on tab-1, and generation 3 on tab-2.
        assert!(relay.event(
            desktop.seq,
            &key,
            &tab("env:t", "tab-1", 2),
            &ScreenTabEventKind::State,
            Some(&ScreenTabReset::Closed),
        ));
        assert!(relay.event(
            desktop.seq,
            &key,
            &tab("env:t", "tab-2", 3),
            &ScreenTabEventKind::State,
            Some(&ScreenTabReset::GuestReplaced),
        ));
        let click = ScreenTabRequest::Click {
            tab_ref: tab("env:t", "tab-1", 2),
            target: ScreenTabTarget::Selector {
                selector: ScreenRelaySelector::new("button").unwrap(),
            },
            button: None,
            count: None,
            modifiers: None,
            checked: None,
            timeout_ms: None,
        };
        let shot = ScreenTabRequest::Screenshot {
            tab_ref: tab("env:t", "tab-2", 2),
            region: None,
            format: None,
            quality: None,
        };
        let r1 = relay.send(&ThreadId::new("t"), click, soon()).await;
        assert!(
            matches!(
                r1,
                TabSend::Answered(ScreenTabOutcome::Refused {
                    reason: ScreenTabRefusalReason::TabClosed,
                    ..
                })
            ),
            "{r1:?}"
        );
        let r2 = relay.send(&ThreadId::new("t"), shot, soon()).await;
        assert!(
            matches!(
                r2,
                TabSend::Answered(ScreenTabOutcome::Refused {
                    reason: ScreenTabRefusalReason::StaleGeneration,
                    ..
                })
            ),
            "{r2:?}"
        );
        assert!(
            desktop.requests().is_empty(),
            "neither closed nor stale request may leave the host"
        );
    }

    #[test]
    fn supported_relay_os_includes_macos_windows_and_linux() {
        assert!(is_supported_relay_os("macos"));
        assert!(is_supported_relay_os("windows"));
        assert!(is_supported_relay_os("linux"));
        assert!(!is_supported_relay_os("freebsd"));
    }

    impl TabSend {
        fn is_answered_ok(&self) -> bool {
            matches!(self, TabSend::Answered(ScreenTabOutcome::Ok { .. }))
        }
    }
}
