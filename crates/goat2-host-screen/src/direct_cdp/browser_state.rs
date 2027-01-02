//! Mutable browser state, session roles, options, and error types split from `browser.rs`.

use super::egress::AgentPolicy;
use super::guard::LoopbackGrants;
use super::stability::cleanup_detached_oopif;
use super::tab::{Context, Controller, Frames, TabEntry, TabLifecycleState};
use super::transport::{CdpError, CdpTarget, CdpTransport};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;
use tokio::time::Instant;

/// Blocking permission descriptors denied via `Browser.setPermission` in headed virtual-screen mode.
pub(crate) fn blocking_permission_descriptors() -> Vec<Value> {
    vec![
        json!({"name": "notifications"}),
        json!({"name": "geolocation"}),
        json!({"name": "camera"}),
        json!({"name": "microphone"}),
        json!({"name": "midi"}),
        json!({"name": "midi", "sysex": true}),
        json!({"name": "clipboard-read"}),
        json!({"name": "local-fonts"}),
        json!({"name": "window-management"}),
        json!({"name": "idle-detection"}),
        json!({"name": "local-network-access"}),
    ]
}

/// Best-effort denial of all 11 blocking permission prompts on `browser_context_id` (or default context).
pub(crate) async fn deny_blocking_permissions(
    transport: &dyn CdpTransport,
    browser_context_id: Option<&str>,
    deadline: Instant,
) {
    for descriptor in blocking_permission_descriptors() {
        let mut params = json!({
            "permission": descriptor,
            "setting": "denied",
        });
        if let Some(ctx) = browser_context_id {
            params["browserContextId"] = json!(ctx);
        }
        if let Err(err) = transport
            .call(
                &CdpTarget::browser(),
                "Browser.setPermission",
                params,
                deadline,
            )
            .await
        {
            tracing::debug!(error = %err, "direct CDP: Browser.setPermission skipped");
        }
    }
}

/// A tab's identity when it is registered.
pub(crate) struct NewTab<'a> {
    pub(crate) thread_key: &'a str,
    pub(crate) context: &'a Arc<Context>,
    pub(crate) target_id: &'a str,
    pub(crate) session: &'a str,
    pub(crate) tab_id: String,
    pub(crate) main_frame_id: String,
    pub(crate) popup: Option<super::tab::PopupOf>,
}

pub(crate) fn new_tab_entry(new: NewTab<'_>) -> TabEntry {
    TabEntry {
        tab_id: new.tab_id,
        thread_key: new.thread_key.to_owned(),
        generation: 1,
        target_id: new.target_id.to_owned(),
        session_id: new.session.to_owned(),
        external_tab_id: None,
        agent_owned: true,
        lifecycle_state: TabLifecycleState::Attached,
        must_look_again: false,
        frame_sessions: HashMap::new(),
        main_frame_id: new.main_frame_id,
        context: new.context.clone(),
        url: "about:blank".to_owned(),
        title: String::new(),
        loader_id: None,
        nav_phase: "idle",
        surface_generation: 1,
        doc_generation: 1,
        controller: Controller::Agent,
        live: Default::default(),
        logs: Default::default(),
        network: Default::default(),
        routes: Default::default(),
        downloads: Default::default(),
        uploads: Default::default(),
        popup: new.popup,
        seen_secrets: Default::default(),
        seen_overflow: false,
        sweep: (false, false),
        needs_fresh_observe: false,
        unknown_effect: false,
        kept: None,
        dialog: None,
        dialog_seq: 0,
        emulation: None,
        world: None,
        pierced_closed_nodes: Default::default(),
        oopif: Default::default(),
        pending_file_chooser: None,
        screenshot_scale: None,
        op_lock: Arc::new(tokio::sync::Mutex::new(())),
        paint_state: Default::default(),
        ime: Default::default(),
        changed: Arc::new(Notify::new()),
        load_fired: true,
    }
}

/// Single-thread owner binding for a persistent named profile's on-disk default browser context.
/// Prevents cross-thread cookie, loopback grant, popup, and origin-grant sharing.
pub(crate) struct PersistentDefault {
    pub(crate) context_id: String,
    pub(crate) grants: LoopbackGrants,
    owner_thread: Mutex<Option<String>>,
}

impl PersistentDefault {
    pub(crate) fn new(context_id: String, grants: LoopbackGrants) -> Self {
        Self {
            context_id,
            grants,
            owner_thread: Mutex::new(None),
        }
    }

    /// Claims the persistent default context for `thread_key` if unclaimed or already owned by it.
    pub(crate) fn claim_for_thread(&self, thread_key: &str) -> bool {
        let mut owner = self.owner_thread.lock().unwrap_or_else(|e| e.into_inner());
        match owner.as_deref() {
            None => {
                *owner = Some(thread_key.to_owned());
                true
            }
            Some(current) => current == thread_key,
        }
    }
}

/// Closed tab ids remembered to answer tab_closed / not_owner (tabManager.ts MAX_CLOSED_TABS).
const MAX_CLOSED_TABS: usize = 4096;
/// Redirect hops remembered for the previous-hop check.
const MAX_HOPS: usize = 2048;

/// The live agent policy, read on every request and connection.
pub(crate) type PolicyFn = Arc<dyn Fn() -> AgentPolicy + Send + Sync>;

/// How to start the browser.
#[derive(Clone)]
pub(crate) struct BrowserOptions {
    pub(crate) executable: PathBuf,
    pub(crate) sandbox: bool,
    pub(crate) allow_loopback: bool,
    pub(crate) policy: PolicyFn,
    /// Open tabs allowed per thread and in total (popups count too).
    pub(crate) max_tabs_per_thread: usize,
    pub(crate) max_tabs_total: usize,
    /// Shared WebSocket instance guard across browser relaunches/reconnects.
    pub(crate) ws_guard: super::stability::WsInstanceGuard,
    /// Shared live per-session origin grant table (no Chrome restart on revoke).
    pub(crate) origin_grants: super::origin_grants::OriginGrantTable,
    /// Shared AEAD sealing key for consent-gated browser state handoff (`None` disables handoff).
    pub(crate) state_seal_key: Option<Arc<goat2_host_secrets::state_seal::StateSealKey>>,
    /// Trusted host-owned registry of explicit browser state handoff consents.
    pub(crate) state_consents: super::state_handoff::StateHandoffConsentRegistry,
    /// Ephemeral throwaway profile (default) or opt-in persistent named profile.
    pub(crate) profile_mode: super::process::ProfileMode,
    /// Opt-in Linux `Xvfb` virtual-screen headed mode.
    pub(crate) virtual_screen: bool,
    #[cfg(target_os = "linux")]
    pub(crate) xvfb_path: Option<PathBuf>,
}

/// What a session is attached to.
#[derive(Clone, Debug)]
pub(crate) enum SessionRole {
    /// The main session of an agent tab.
    Tab(String),
    /// A frame or worker under a tab, or a context-level worker.
    Child {
        tab: Option<String>,
        context: Option<String>,
        worker_url: Option<String>,
    },
}

/// Mutable browser state, behind one lock.
#[derive(Default)]
pub(crate) struct State {
    pub(crate) tabs: HashMap<String, TabEntry>,
    pub(crate) sessions: HashMap<String, SessionRole>,
    /// Each thread's shared context.
    pub(crate) thread_contexts: HashMap<String, Arc<Context>>,
    /// Every context by id (shared and incognito).
    pub(crate) contexts: HashMap<String, Arc<Context>>,
    pub(crate) frames: Frames,
    /// Which frame each script context of a child session belongs to (oopif.rs).
    pub(crate) child_contexts: super::oopif::ChildContexts,
    pub(crate) hops: HashMap<String, String>,
    hop_order: VecDeque<String>,
    /// New pages without an opener, until it is known whose they are (new_pages.rs).
    pub(crate) new_pages: super::new_pages::NewPages,
    /// The last popup number given out under each root opener tab (never reused).
    pub(crate) popup_seq: HashMap<String, u64>,
    /// Popups being adopted: target id -> (thread, context id). They hold a tab slot until they are registered
    /// or discarded, so simultaneous popups cannot pass the tab limits together.
    pub(crate) adopting: HashMap<String, (String, String)>,
    closed: HashMap<String, String>,
    closed_order: VecDeque<String>,
}

impl State {
    pub(crate) fn remember_hop(&mut self, request_id: &str, url: &str) {
        if self.hops.len() >= MAX_HOPS
            && let Some(oldest) = self.hop_order.pop_front()
        {
            self.hops.remove(&oldest);
        }
        if self
            .hops
            .insert(request_id.to_owned(), url.to_owned())
            .is_none()
        {
            self.hop_order.push_back(request_id.to_owned());
        }
    }

    fn remember_closed(&mut self, tab_id: &str, thread_key: &str) {
        if self.closed.len() >= MAX_CLOSED_TABS
            && let Some(oldest) = self.closed_order.pop_front()
        {
            self.closed.remove(&oldest);
        }
        self.closed.insert(tab_id.to_owned(), thread_key.to_owned());
        self.closed_order.push_back(tab_id.to_owned());
    }

    /// The thread a closed tab belonged to.
    pub(crate) fn closed_thread(&self, tab_id: &str) -> Option<&str> {
        self.closed.get(tab_id).map(String::as_str)
    }

    /// Open tabs of `thread` and in total, counting popups still being adopted.
    pub(crate) fn tab_counts(&self, thread: &str) -> (usize, usize) {
        let per_thread = self
            .tabs
            .values()
            .filter(|t| t.thread_key == thread)
            .count()
            + self.adopting.values().filter(|(t, _)| t == thread).count();
        (per_thread, self.tabs.len() + self.adopting.len())
    }

    /// Forgets a tab (closed, crashed or detached) and cleans up its frames and OOPIF sessions.
    pub(crate) fn drop_tab(&mut self, tab_id: &str) -> Option<TabEntry> {
        let mut tab = self.tabs.remove(tab_id)?;
        tab.lifecycle_state = TabLifecycleState::Closed;
        self.sessions.remove(&tab.session_id);
        self.sessions.retain(
            |_, role| !matches!(role, SessionRole::Child { tab: Some(t), .. } if t == tab_id),
        );
        let child_frames: Vec<String> = tab.frame_sessions.keys().cloned().collect();
        for fid in child_frames {
            cleanup_detached_oopif(self, None, Some(&fid), None);
        }
        cleanup_detached_oopif(self, None, Some(&tab.main_frame_id), None);
        self.remember_closed(tab_id, &tab.thread_key);
        tab.changed.notify_waiters();
        Some(tab)
    }
}

/// Why a tab could not be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OpenError {
    Expired,
    Unavailable,
}

impl From<CdpError> for OpenError {
    fn from(error: CdpError) -> Self {
        match error {
            CdpError::Timeout => Self::Expired,
            _ => Self::Unavailable,
        }
    }
}
