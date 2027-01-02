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
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::Ordering;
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

/// The desktop reads where to screen captures in the policy it gets. One without it refuses a policy that names it, so
/// it is left out there, and that desktop goes on screening every site.
pub const CAPTURE_REDACTION_CAPABILITY: &str = "browser_capture_redaction";

/// The desktop's capability to replace a field's text, choose an option by its index and paste. An older one ignores
/// the `replace` of a request and would add to the text, so without it these requests are refused before they are sent.
pub const FIELD_WRITES_CAPABILITY: &str = "browser_field_writes";

/// Advertised by an attached desktop when it cannot host or bootstrap browser tabs (e.g. quitting or hidden-window
/// bootstrap failed; #7090). `is_attached()` stays true for non-tab capabilities like permission guides, while
/// `tabs_available()` returns false so `availability.tab` never falsely reports available.
pub const TABS_UNAVAILABLE_CAPABILITY: &str = "tabs_unavailable";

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
    /// True when the GOAT desktop app's browser relay is currently attached to this host.
    fn desktop_attached(&self) -> bool {
        false
    }
    /// Browser engine bound to `tab_id` on `thread`, when known.
    fn tab_engine(
        &self,
        _thread: &ThreadId,
        _tab_id: &str,
    ) -> Option<goat2_contracts::BrowserEngine> {
        None
    }
    /// Why no browser can serve a call right now, when the port knows (asked only after a send
    /// answered [TabSend::Unavailable]). None keeps the generic "no desktop browser" refusal.
    fn unavailable_reason(&self) -> Option<TabUnavailableReason> {
        None
    }
    /// The headless browser install behind a [TabUnavailableReason::BrowserNotInstalled], when one ran.
    fn browser_install_note(&self) -> Option<BrowserInstallNote> {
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
    /// browser defense-in-depth upload containment, `direct_cdp::ops_upload`).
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
    /// Notifies connected external browser engines (such as Chrome MV3) that an agent turn ended
    /// so idle debugger attachments can release cleanly.
    async fn notify_turn_ended(&self, _thread: &ThreadId) {}
    /// Which browser serves the thread's tab `tab_id` (or its next tab, without one), when this port knows.
    fn backend_of(
        &self,
        _thread: &ThreadId,
        _tab_id: Option<&str>,
    ) -> Option<goat2_contracts::EngineBackend> {
        None
    }
    /// A run of the thread finished: from now on it claims no tab. Answers the last request numbered so far when
    /// the thread may hold claimed tabs, for [Self::release_claims].
    fn finish_run(&self, _thread: &ThreadId, _run_id: &str) -> Option<ScreenRelayRequestId> {
        None
    }
    /// Gives the person back the tabs of the thread claimed up to `through`; closes none.
    async fn release_claims(&self, _thread: &ThreadId, _through: ScreenRelayRequestId) {}
    /// Returns the host's Chrome MV3 Native Messaging broker handle, when configured.
    fn chrome_bridge_broker(
        &self,
    ) -> Option<crate::chrome_bridge::broker::ChromeBridgeBrokerHandle> {
        None
    }
    /// Consumes the granular non-secret `locator_error` and `submission_diagnostics` captured from
    /// the last credential fill on `(thread, tab_id)`.
    fn take_last_fill_diagnostics(
        &self,
        _thread: &ThreadId,
        _tab_id: &str,
    ) -> Option<(
        Option<crate::screen::auth_diagnostics::LocatorError>,
        Option<crate::screen::auth_diagnostics::SubmissionDiagnostics>,
    )> {
        None
    }
    /// Trusted host-owned registry of browser state handoff consents, when supported.
    fn state_consents(
        &self,
    ) -> Option<&crate::direct_cdp::state_handoff::StateHandoffConsentRegistry> {
        None
    }
    /// AEAD sealing key for browser state handoff, when supported.
    fn state_seal_key(&self) -> Option<Arc<goat2_host_secrets::state_seal::StateSealKey>> {
        None
    }
    /// Resolves a live tab ref for browser state handoff on `thread`.
    fn resolve_state_tab(&self, _thread: &ThreadId, _tab_id: &str) -> Option<ScreenTabRef> {
        None
    }
    /// Low-level consent-gated AEAD state export on a resolved tab.
    async fn export_browser_state_raw(
        &self,
        _thread: &ThreadId,
        _tab_ref: ScreenTabRef,
        _consent_id: &str,
        _deadline: Instant,
    ) -> TabSend {
        TabSend::Unavailable
    }
    /// Low-level consent-gated AEAD state import on a resolved tab.
    async fn import_browser_state_raw(
        &self,
        _thread: &ThreadId,
        _tab_ref: ScreenTabRef,
        _consent_id: &str,
        _sealed_state: goat2_host_secrets::state_seal::SealedBrowserStateEnvelope,
        _navigate_url: Option<&str>,
        _deadline: Instant,
    ) -> TabSend {
        TabSend::Unavailable
    }
    /// Registers an explicit human-approved origin-scoped browser state handoff consent.
    #[allow(clippy::too_many_arguments)] // -- mirrors StateHandoffConsent fields directly
    fn register_state_handoff_consent(
        &self,
        _thread: &ThreadId,
        _op: crate::direct_cdp::state_handoff::StateHandoffOp,
        _origins: &[String],
        _include_cookies: bool,
        _include_storage: bool,
        _ttl_ms: u64,
        _consent_id: Option<&str>,
    ) -> Result<
        crate::direct_cdp::state_handoff::StateHandoffConsent,
        crate::screen::state_handoff::BrowserStateHandoffError,
    > {
        Err(
            crate::screen::state_handoff::BrowserStateHandoffError::Unavailable(
                "Browser state handoff is not available on this tab port.".into(),
            ),
        )
    }
    /// Revokes a registered browser state handoff consent by id.
    fn revoke_state_handoff_consent(&self, _consent_id: &str) -> bool {
        false
    }
    /// Consent-gated AEAD state export returning only an opaque handle & non-secret counts.
    async fn export_browser_state_handle(
        &self,
        _thread: &ThreadId,
        _tab_id: &str,
        _consent_id: &str,
        _deadline: Instant,
    ) -> Result<
        crate::screen::state_handoff::OpaqueStateExportReceipt,
        crate::screen::state_handoff::BrowserStateHandoffError,
    > {
        Err(
            crate::screen::state_handoff::BrowserStateHandoffError::Unavailable(
                "Browser state handoff is not available on this tab port.".into(),
            ),
        )
    }
    /// Consent-gated AEAD state import from an opaque handle or sealed envelope.
    async fn import_browser_state_handle(
        &self,
        _thread: &ThreadId,
        _tab_id: &str,
        _consent_id: &str,
        _source: crate::screen::state_handoff::BrowserStateImportSource,
        _navigate_url: Option<&str>,
        _deadline: Instant,
    ) -> Result<
        crate::direct_cdp::state_handoff::StateHandoffReceipt,
        crate::screen::state_handoff::BrowserStateHandoffError,
    > {
        Err(
            crate::screen::state_handoff::BrowserStateHandoffError::Unavailable(
                "Browser state handoff is not available on this tab port.".into(),
            ),
        )
    }
}

/// A structured reason for [TabSend::Unavailable], surfaced to agents as the error code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabUnavailableReason {
    /// No desktop browser is attached and the headless browser found no installed browser
    /// (`browser_not_installed`).
    BrowserNotInstalled,
    /// No desktop browser is attached and the headless browser is not ready.
    HelperUnavailable,
}

/// Where GOAT's one-time headless browser install stands, added to a `browser_not_installed` refusal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserInstallNote {
    /// The download is still running; the call can be run again shortly.
    Installing,
    /// The download or its check failed, with the reason.
    Failed(String),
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
        // A request whose caller lost its grant while it waited in the queue is refused here,
        // before anything is written (a person's live-view close, [super::admission]).
        let revoked = current
            .pending
            .get(&id)
            .and_then(|pending| pending.grant.as_ref())
            .is_some_and(|grant| !grant.allows());
        if revoked {
            if let Some(pending) = current.pending.remove(&id) {
                let _ = pending
                    .answer
                    .send(Answer::Outcome(ScreenTabOutcome::Refused {
                        reason: ScreenTabRefusalReason::NotAuthorized,
                        receipt: None,
                        diagnostic: None,
                    }));
            }
            return None;
        }
        // A tab that went stale or closed while this request waited in the queue is refused
        // here, before anything is written.
        if let Some(reason) = tab.as_ref().and_then(|t| tab_refusal(&state.tabs, t)) {
            if let Some(pending) = current.pending.remove(&id) {
                let _ = pending
                    .answer
                    .send(Answer::Outcome(ScreenTabOutcome::Refused {
                        reason,
                        receipt: None,
                        diagnostic: None,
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
    /// The caller's grant when it sent the request in an [super::admission] scope: read again at
    /// write admission, so a request whose caller lost it while queued is never written.
    grant: Option<super::admission::Admission>,
}

struct Attachment {
    seq: u64,
    epoch: ScreenRelayEpoch,
    next_request: u64,
    sink: RelaySink,
    pending: HashMap<String, Pending>,
    caps: DesktopCaps,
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
    claims: Claims,
    list: tab_list::ListState,
}

/// How often, and how long each time, a release waits for the desktop's answer.
const RELEASE_ATTEMPTS: usize = 3;
const RELEASE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(20);

/// Runs whose finish is remembered; a claim of a run that ended longer ago has lost its cell long since.
const FINISHED_RUNS_KEPT: usize = 512;

/// Which threads borrowed a tab of the person's Desktop browser since their last run ended, and the runs that
/// may not borrow one any more (claim_run.rs).
#[derive(Default)]
struct Claims {
    threads: std::collections::HashSet<String>,
    finished: VecDeque<String>,
}

impl Claims {
    /// Admits one claim, under the lock that numbers it: a claim numbered now is seen by [Self::finish].
    fn admit(&mut self, thread_key: &str, run: Option<&str>) -> bool {
        let live = run.is_some_and(|run| !self.finished.iter().any(|r| r == run));
        if live {
            self.threads.insert(thread_key.to_owned());
        }
        live
    }

    /// Ends the run; whether its thread may hold a claimed tab.
    fn finish(&mut self, thread_key: &str, run: &str) -> bool {
        if self.finished.len() >= FINISHED_RUNS_KEPT {
            self.finished.pop_front();
        }
        self.finished.push_back(run.to_owned());
        self.threads.remove(thread_key)
    }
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
    /// Counts the lists attached desktops finished ([TabRelay::list_changes]).
    list_changed: tokio::sync::watch::Sender<u64>,
    started_at: Instant,
    /// Synchronous gate-generation signal bumped immediately on local human takeover, tab close,
    /// or indeterminate owner transitions so mid-flight/queued live browser JPEGs are fenced
    /// without waiting for an async broadcast consumer.
    live_frames_signal: OnceLock<Arc<super::live_frames::LiveStateSignal>>,
    surface_icon_store: OnceLock<super::supervisor::SurfaceIconStoreFn>,
    /// Bounded in-memory `(thread_key, tab_id) -> (origin, sha256_hash)` map populated by
    /// side-channel `ScreenTabFavicon` frames; never retains raw base64 bytes.
    tab_favicons: Mutex<HashMap<(String, String), (String, String)>>,
    /// The person's agent browser policy (Track 6A-2), set by [super::headless_browser::FallbackTabPort]; stamped on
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
        ScreenTabRequest::Close { tab_ref, .. }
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
        | ScreenTabRequest::HumanNavigate { tab_ref, .. }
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
        | ScreenTabRequest::DomSettle { tab_ref, .. }
        | ScreenTabRequest::WaitForDownload { tab_ref, .. }
        | ScreenTabRequest::Pdf { tab_ref, .. }
        | ScreenTabRequest::ExportHar { tab_ref, .. }
        | ScreenTabRequest::Route { tab_ref, .. }
        | ScreenTabRequest::Unroute { tab_ref, .. }
        | ScreenTabRequest::ClearStorage { tab_ref, .. }
        | ScreenTabRequest::FillSecret { tab_ref, .. }
        | ScreenTabRequest::FillLogin { tab_ref, .. }
        | ScreenTabRequest::FillCard { tab_ref, .. }
        | ScreenTabRequest::Paste(goat2_contracts::screen_relay::ScreenTabPaste {
            tab_ref, ..
        })
        | ScreenTabRequest::Extract(goat2_contracts::screen_relay::ScreenTabExtract {
            tab_ref,
            ..
        })
        | ScreenTabRequest::Collect(goat2_contracts::screen_relay::ScreenTabCollect {
            tab_ref,
            ..
        }) => Some(tab_ref),
        ScreenTabRequest::Open { .. }
        | ScreenTabRequest::OpenWithProfile { .. }
        | ScreenTabRequest::OpenInEngine { .. }
        | ScreenTabRequest::ListTabs {}
        | ScreenTabRequest::ListEngineTabs { .. }
        | ScreenTabRequest::ReleaseClaimedTabs { .. }
        | ScreenTabRequest::ClaimExternalTab { .. }
        | ScreenTabRequest::SelectTab { .. }
        | ScreenTabRequest::ReadInbox(_)
        | ScreenTabRequest::ClearInbox(_)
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

mod tab_list;
mod tab_relay;

pub use tab_list::{DesktopCaps, TAB_LIST_CAPABILITY, TABS_LISTED_CAPABILITY, TabList};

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

    fn desktop_attached(&self) -> bool {
        self.is_attached()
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

    fn finish_run(&self, thread: &ThreadId, run_id: &str) -> Option<ScreenRelayRequestId> {
        let thread_key = self.thread_key(thread)?;
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !state.claims.finish(thread_key.as_str(), run_id) {
            return None;
        }
        // Without an attachment there is nothing to release: a desktop ends its claims with its connection.
        let current = state.current.as_ref()?;
        self.request_id(current, current.next_request)
    }

    async fn release_claims(&self, thread: &ThreadId, through: ScreenRelayRequestId) {
        // The answer counts: until the desktop says so the tabs may still be borrowed. Repeating it is harmless,
        // and a desktop that attached since ignores it (it holds no claim of the earlier attachment).
        for _ in 0..RELEASE_ATTEMPTS {
            let request = ScreenTabRequest::ReleaseClaimedTabs {
                through: through.clone(),
            };
            match self
                .send(thread, request, Instant::now() + RELEASE_DEADLINE)
                .await
            {
                TabSend::NoAnswer | TabSend::NotSent => {}
                // An older desktop cannot claim either.
                TabSend::Answered(
                    ScreenTabOutcome::Ok { .. }
                    | ScreenTabOutcome::Refused {
                        reason: ScreenTabRefusalReason::UnsupportedOp,
                        ..
                    },
                ) => return,
                TabSend::Answered(_) | TabSend::Unavailable => break,
            }
        }
        // Not confirmed: the end of the thread's next run releases again, up to its own last request.
        if let Some(thread_key) = self.thread_key(thread) {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.claims.threads.insert(thread_key.as_str().to_owned());
        }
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
                diagnostic: None,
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
        let unsupported = policy.is_restrictive()
            && !matches!(
                request,
                ScreenTabRequest::Close { .. } | ScreenTabRequest::ReleaseClaimedTabs { .. }
            );
        let writes_field = matches!(
            request,
            ScreenTabRequest::Paste(_)
                | ScreenTabRequest::Select { index: Some(_), .. }
                // An older desktop could press the key wherever the focus is.
                | ScreenTabRequest::PressKey {
                    target: Some(_),
                    ..
                }
                | ScreenTabRequest::TypeText {
                    replace: Some(true),
                    ..
                }
        );
        let claims = matches!(request, ScreenTabRequest::ClaimExternalTab { .. });
        let claim_run = claims.then(super::claim_run::current).flatten();
        let claim_thread = thread_key.as_str().to_owned();
        // Set under the lock that also queues the frame, so it is about the desktop that gets it.
        let reads_capture_redaction = std::sync::atomic::AtomicBool::new(false);
        let queued = self
            .queue_and_wait(
                deadline,
                tab.clone(),
                receipt_for,
                Kind::Tab,
                // Checked under the lock that admits the send: an event that lands meanwhile is
                // seen either here or not at all before this request is queued.
                |state| {
                    let current = state.current.as_ref();
                    if current.is_some_and(|a| !a.caps.tabs_available) {
                        return Some(TabSend::Unavailable);
                    }
                    reads_capture_redaction.store(
                        current.is_some_and(|a| a.caps.capture_redaction),
                        Ordering::Relaxed,
                    );
                    if unsupported && current.is_some_and(|a| !a.caps.blocked_hosts) {
                        return Some(refused(ScreenTabRefusalReason::BlockedHostsUnsupported));
                    }
                    if writes_field && current.is_some_and(|a| !a.caps.field_writes) {
                        return Some(refused(ScreenTabRefusalReason::UnsupportedOp));
                    }
                    if claims && !state.claims.admit(&claim_thread, claim_run.as_deref()) {
                        return Some(refused(ScreenTabRefusalReason::Expired));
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
                    browser_policy: goat2_contracts::screen_relay::ScreenBrowserPolicy {
                        capture_redaction: policy
                            .capture_redaction
                            .filter(|_| reads_capture_redaction.load(Ordering::Relaxed)),
                        ..policy
                    },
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
pub mod fake;

#[cfg(test)]
mod tab_list_tests;
#[cfg(test)]
mod tests;
