//! Mutable browser state, session roles, options, and error types split from `browser.rs`.

use super::egress::AgentPolicy;
use super::stability::cleanup_detached_oopif;
use super::tab::{Context, Frames, TabEntry, TabLifecycleState};
use super::transport::CdpError;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

/// Closed tab ids remembered to answer tab_closed / not_owner (tabManager.ts MAX_CLOSED_TABS).
const MAX_CLOSED_TABS: usize = 4096;
/// Redirect hops remembered for the previous-hop check.
const MAX_HOPS: usize = 2048;
/// Cap on buffered early `tab.updated` snapshots awaiting `register_external_tab`.
const MAX_PENDING_EXTERNAL_UPDATES: usize = 64;
/// TTL for buffered early `tab.updated` snapshots.
const PENDING_EXTERNAL_UPDATE_TTL: Duration = Duration::from_secs(30);

/// Buffered `tab.updated` snapshot for an external tab that arrived between `createTab` and
/// `register_external_tab`.
#[derive(Clone, Debug)]
pub(crate) struct PendingExternalUpdate {
    pub(crate) url: Option<String>,
    pub(crate) title: Option<String>,
    pub(crate) status: Option<String>,
    pub(crate) discarded: bool,
    pub(crate) minimized: Option<bool>,
    pub(crate) updated_at: Instant,
}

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
    /// Early `tab.updated` frames for external tabs not yet inserted into `tabs`.
    pub(crate) pending_external_updates: HashMap<i64, PendingExternalUpdate>,
    closed: HashMap<String, String>,
    closed_order: VecDeque<String>,
}

impl State {
    pub(crate) fn record_pending_external_update(
        &mut self,
        external_tab_id: i64,
        url: Option<String>,
        title: Option<String>,
        status: Option<String>,
        discarded: bool,
        minimized: Option<bool>,
    ) {
        let now = Instant::now();
        self.pending_external_updates.retain(|_, entry| {
            now.saturating_duration_since(entry.updated_at) <= PENDING_EXTERNAL_UPDATE_TTL
        });
        if !self.pending_external_updates.contains_key(&external_tab_id)
            && self.pending_external_updates.len() >= MAX_PENDING_EXTERNAL_UPDATES
            && let Some(oldest_id) = self
                .pending_external_updates
                .iter()
                .min_by_key(|(_, entry)| entry.updated_at)
                .map(|(id, _)| *id)
        {
            self.pending_external_updates.remove(&oldest_id);
        }
        let entry = self
            .pending_external_updates
            .entry(external_tab_id)
            .or_insert_with(|| PendingExternalUpdate {
                url: None,
                title: None,
                status: None,
                discarded,
                minimized: None,
                updated_at: now,
            });
        if let Some(u) = url {
            entry.url = Some(u);
        }
        if let Some(t) = title {
            entry.title = Some(t);
        }
        if let Some(s) = status {
            entry.status = Some(s);
        }
        entry.discarded = discarded;
        if let Some(m) = minimized {
            entry.minimized = Some(m);
        }
        entry.updated_at = now;
    }

    pub(crate) fn take_pending_external_update(
        &mut self,
        external_tab_id: i64,
    ) -> Option<PendingExternalUpdate> {
        let now = Instant::now();
        let entry = self.pending_external_updates.remove(&external_tab_id)?;
        (now.saturating_duration_since(entry.updated_at) <= PENDING_EXTERNAL_UPDATE_TTL)
            .then_some(entry)
    }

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
