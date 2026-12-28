//! Desktop-first [FallbackTabPort] with per-tab backend affinity.

use super::*;

pub(crate) fn request_tab(request: &ScreenTabRequest) -> Option<&ScreenTabRef> {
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
        | ScreenTabRequest::FillCard { tab_ref, .. } => Some(tab_ref),
        ScreenTabRequest::Open { .. }
        | ScreenTabRequest::OpenWithProfile { .. }
        | ScreenTabRequest::OpenInEngine { .. }
        | ScreenTabRequest::ListTabs {}
        | ScreenTabRequest::ListEngineTabs { .. }
        | ScreenTabRequest::ClaimExternalTab { .. }
        | ScreenTabRequest::ReleaseClaimedTabs { .. }
        | ScreenTabRequest::SelectTab { .. }
        | ScreenTabRequest::Receipt { .. }
        | ScreenTabRequest::Unknown(_) => None,
    }
}

pub(crate) fn request_tab_owned(request: &ScreenTabRequest) -> Option<ScreenTabRef> {
    if let Some(tab) = request_tab(request) {
        return Some(tab.clone());
    }
    if let ScreenTabRequest::Unknown(unknown) = request
        && let Some(raw_tab) = unknown.fields.get("tabRef")
    {
        return serde_json::from_value::<ScreenTabRef>(raw_tab.clone()).ok();
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TabBackend {
    Desktop,
    Headless,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TabOwnerRecord {
    pub(super) backend: TabBackend,
    pub(super) generation: u64,
    pub(super) seq: u64,
}

#[derive(Default)]
pub(super) struct TabOwners {
    pub(super) by_tab: HashMap<(String, String), TabOwnerRecord>,
    pub(super) order: VecDeque<(String, String)>,
    pub(super) next_seq: u64,
}

impl TabBackend {
    fn contract(self) -> EngineBackend {
        match self {
            Self::Desktop => EngineBackend::Desktop,
            Self::Headless => EngineBackend::Headless,
        }
    }
}

impl TabOwners {
    /// The backend that serves a tab the agent names by its recorded or its bare id.
    fn named(&self, thread_key: &str, tab_id: &str) -> Option<TabBackend> {
        self.by_tab
            .iter()
            .find(|((thread, id), _)| {
                thread == thread_key && (id == tab_id || bare_tab_id(id).as_deref() == Some(tab_id))
            })
            .map(|(_, record)| record.backend)
    }

    fn holds(&self, thread_key: &str, backend: TabBackend) -> bool {
        self.by_tab
            .iter()
            .any(|((thread, _), record)| thread == thread_key && record.backend == backend)
    }

    pub(super) fn get(&self, key: &(String, String)) -> Option<TabBackend> {
        self.by_tab.get(key).map(|record| record.backend)
    }

    pub(super) fn record(
        &mut self,
        thread_id: String,
        tab_id: String,
        backend: TabBackend,
        generation: u64,
    ) {
        self.next_seq = self.next_seq.saturating_add(1);
        let seq = self.next_seq;
        let key = (thread_id, tab_id);
        if let Some(existing) = self.by_tab.get_mut(&key) {
            existing.backend = backend;
            existing.generation = existing.generation.max(generation);
            existing.seq = seq;
            return;
        }
        while self.by_tab.len() >= TABS_KEPT {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.by_tab.remove(&oldest);
        }
        self.order.push_back(key.clone());
        self.by_tab.insert(
            key,
            TabOwnerRecord {
                backend,
                generation,
                seq,
            },
        );
    }

    pub(super) fn forget(&mut self, key: &(String, String)) {
        if self.by_tab.remove(key).is_some()
            && let Some(pos) = self.order.iter().position(|k| k == key)
        {
            self.order.remove(pos);
        }
    }

    /// The tab named `tab_id`, or the thread's newest one on a browser that is `reachable`.
    pub(super) fn resolve_for_thread(
        &self,
        thread_key: &str,
        tab_id: Option<&str>,
        reachable: impl Fn(TabBackend) -> bool,
    ) -> Option<(String, TabOwnerRecord)> {
        if let Some(wanted) = tab_id {
            let key = (thread_key.to_owned(), wanted.to_owned());
            return self.by_tab.get(&key).copied().map(|rec| (key.1, rec));
        }
        self.by_tab
            .iter()
            .filter(|((tk, _), rec)| tk == thread_key && reachable(rec.backend))
            .max_by_key(|(_, rec)| rec.seq)
            .map(|((_, tid), rec)| (tid.clone(), *rec))
    }
}

/// Desktop-first [TabPort] that falls back to a headless [HeadlessBrowser] when no desktop
/// relay is attached, preserving per-tab backend affinity so a tab opened on one backend is
/// never silently routed to the other.
pub struct FallbackTabPort {
    pub(super) desktop: Arc<TabRelay>,
    pub(super) headless: Option<Arc<HeadlessBrowser>>,
    pub(super) tab_owners: Mutex<TabOwners>,
    /// The person's live browser policy source (Track 6A-2).
    pub(super) browser_policy:
        OnceLock<Arc<dyn crate::screen::browser_policy::BrowserPolicySource>>,
    /// The last policy handed to both browsers, with its generation (grows by one per change).
    pub(super) sent_policy:
        tokio::sync::Mutex<Option<goat2_contracts::screen_relay::ScreenBrowserPolicy>>,
}

impl std::fmt::Debug for FallbackTabPort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FallbackTabPort")
            .field("desktop_ready", &self.desktop_ready())
            .field("headless_configured", &self.headless.is_some())
            .finish()
    }
}

impl FallbackTabPort {
    pub fn new(desktop: Arc<TabRelay>, headless: Option<Arc<HeadlessBrowser>>) -> Self {
        Self {
            desktop,
            headless,
            tab_owners: Mutex::new(TabOwners::default()),
            browser_policy: OnceLock::new(),
            sent_policy: tokio::sync::Mutex::new(None),
        }
    }

    /// Installs the person's live browser policy (host_open, the same source as the supervisor's tab gate) and
    /// applies every change to both browsers as it happens (Track 6A-2): the settings watch wakes
    /// [Self::apply_browser_policy], so an open agent page loses access to a newly blocked host (or to everything,
    /// when agent access is turned off) without waiting for the next tab call.
    pub fn set_browser_policy(
        self: &Arc<Self>,
        policy: Arc<dyn crate::screen::browser_policy::BrowserPolicySource>,
        mut changes: tokio::sync::watch::Receiver<goat2_contracts::HostSettings>,
    ) {
        if self.browser_policy.set(policy).is_err() {
            return;
        }
        // A host opened outside a Tokio runtime (sync tests) gets no watcher; every send still applies the live policy
        // first ([Self::apply_browser_policy]), so no request ever carries an older one. Hosts run inside a runtime.
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let port = Arc::downgrade(self);
        let attached = self.desktop.attach_signal();
        let mut fence = goat2_engine_api::vault_fence::changes();
        runtime.spawn(async move {
            loop {
                let Some(live) = port.upgrade() else { return };
                live.apply_browser_policy().await;
                drop(live);
                tokio::select! {
                    changed = changes.changed() => {
                        if changed.is_err() {
                            // The settings store is gone: the source now denies; apply that once more and stop.
                            if let Some(live) = port.upgrade() {
                                live.apply_browser_policy().await;
                            }
                            return;
                        }
                    }
                    // The host's own ports are closed to agents from now on, or open again.
                    Ok(()) = fence.changed() => {}
                    () = attached.notified() => {
                        // A desktop attached: one that cannot enforce a restrictive policy loses its agent tabs now.
                        let Some(live) = port.upgrade() else { return };
                        if !live.desktop.enforces_policy() {
                            live.close_desktop_agent_tabs().await;
                        }
                    }
                }
            }
        });
    }

    /// Builds the live policy over the settings watch, installs it here ([Self::set_browser_policy]) and returns it
    /// for the supervisor's tab gate, so the gate and both browsers read one source (host_open).
    pub fn install_browser_policy(
        self: &Arc<Self>,
        settings: tokio::sync::watch::Receiver<goat2_contracts::HostSettings>,
    ) -> Arc<dyn crate::screen::browser_policy::BrowserPolicySource> {
        let policy: Arc<dyn crate::screen::browser_policy::BrowserPolicySource> = Arc::new(
            crate::screen::browser_policy::SettingsBrowserPolicy::new(settings.clone()),
        );
        self.set_browser_policy(policy.clone(), settings);
        policy
    }

    /// Reads the live policy and, when it changed, gives it the next generation and installs it in both browsers
    /// (pushed to a capable desktop and the headless browser; an incapable desktop's agent tabs are closed). Also
    /// runs before every send, so a request never carries a policy older than the settings.
    pub async fn apply_browser_policy(&self) {
        let Some(source) = self.browser_policy.get() else {
            return;
        };
        let live = source.browser_policy();
        let mut sent = self.sent_policy.lock().await;
        let capture_redaction = Some(live.capture_redaction);
        let (agent_access, hosts) = (live.allows_agents(), live.blocked_hosts);
        if sent.as_ref().is_some_and(|p| {
            p.agent_access == agent_access
                && p.blocked_browser_hosts == hosts
                && p.capture_redaction == capture_redaction
        }) {
            return;
        }
        let policy = goat2_contracts::screen_relay::ScreenBrowserPolicy {
            generation: sent.as_ref().map_or(1, |p| p.generation + 1),
            agent_access,
            blocked_browser_hosts: hosts,
            capture_redaction,
        };
        *sent = Some(policy.clone());
        if !self.desktop.set_browser_policy(policy.clone()) {
            self.close_desktop_agent_tabs().await;
        }
        if let Some(headless) = &self.headless {
            headless.set_browser_policy(policy).await;
            drop(sent);
            self.recheck_headless(agent_access).await;
        }
    }

    /// An older desktop cannot enforce the policy: close every agent tab it has shown (Close is still served to it).
    async fn close_desktop_agent_tabs(&self) {
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        for tab_ref in self.desktop.open_tabs() {
            if let Some(thread) = self.desktop.thread_of(tab_ref.thread_id.as_str()) {
                let _ = self
                    .desktop
                    .send(
                        &thread,
                        ScreenTabRequest::Close {
                            tab_ref,
                            by_person: None,
                        },
                        deadline,
                    )
                    .await;
            }
        }
    }

    pub fn desktop_ready(&self) -> bool {
        self.desktop.serves() && self.desktop.tabs_available()
    }

    pub fn headless_ready(&self) -> bool {
        self.headless
            .as_ref()
            .is_some_and(|h| h.readiness() == HeadlessReadiness::Ready)
    }

    pub fn tabs_ready(&self) -> bool {
        self.desktop_ready() || self.headless_ready()
    }

    pub fn availability_json(&self) -> Value {
        if self.tabs_ready() {
            json!({"kind": "tab", "available": true})
        } else if !self.desktop_ready()
            && self
                .headless
                .as_ref()
                .is_some_and(|h| h.readiness() == HeadlessReadiness::BrowserNotInstalled)
        {
            json!({"kind": "tab", "available": false, "reason": "browser_not_installed"})
        } else {
            json!({"kind": "tab", "available": false, "reason": "helper_unavailable"})
        }
    }

    pub async fn shutdown(&self) {
        if let Some(headless) = &self.headless {
            headless.shutdown().await;
            for tab in self.desktop.all_headless_tabs() {
                self.desktop.tab_closed(&tab, false);
            }
        }
    }

    /// Resolves the live [ScreenTabRef] for `thread` (specific `tab_id`, or the newest open tab).
    pub fn resolve_live_tab(
        &self,
        thread: &ThreadId,
        tab_id: Option<&str>,
    ) -> Option<ScreenTabRef> {
        let thread_key = self.desktop.thread_key(thread)?;
        // Desktop relay tracks live owners + closes authoritatively when attached.
        if self.desktop_ready() {
            let owners = self.desktop.desktop_tabs(thread);
            let matched = if let Some(wanted) = tab_id {
                owners
                    .into_iter()
                    .find(|entry| !entry.closed && entry.tab_ref.tab_id.as_str() == wanted)
            } else {
                owners
                    .into_iter()
                    .filter(|entry| !entry.closed)
                    .max_by_key(|entry| entry.sequence)
            };
            if let Some(entry) = matched {
                return Some(entry.tab_ref);
            }
        }
        let desktop = self.desktop_ready();
        let headless = self.headless.as_ref().is_some_and(|h| !h.is_closed());
        let found = self
            .tab_owners
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .resolve_for_thread(thread_key.as_str(), tab_id, |backend| match backend {
                TabBackend::Desktop => desktop,
                TabBackend::Headless => headless,
            });
        let Some((resolved_tab_id, record)) = found else {
            // A live view that lost the tab for a moment forgot its browser; the list still has it.
            if !headless {
                return None;
            }
            let open = self.desktop.headless_tabs(thread).into_iter();
            return open
                .filter(|entry| tab_id.is_none_or(|id| entry.tab_ref.tab_id.as_str() == id))
                .max_by_key(|entry| entry.sequence)
                .map(|entry| entry.tab_ref);
        };
        match record.backend {
            TabBackend::Desktop if !desktop => return None,
            TabBackend::Headless if !headless => return None,
            _ => {}
        }
        let parsed_tab_id = goat2_contracts::screen_relay::ScreenRelayTabId::new(resolved_tab_id)?;
        Some(ScreenTabRef {
            thread_id: ThreadId::new(thread_key.as_str()),
            tab_id: parsed_tab_id,
            generation: record.generation.max(1),
        })
    }

    /// Live per-session origin grant table for the headless browser, when configured.
    pub fn origin_grants(&self) -> Option<&crate::direct_cdp::origin_grants::OriginGrantTable> {
        self.headless.as_ref().and_then(|h| h.origin_grants())
    }

    /// Trusted host-owned registry of browser state handoff consents, when headless is configured.
    pub fn state_consents(
        &self,
    ) -> Option<&crate::direct_cdp::state_handoff::StateHandoffConsentRegistry> {
        self.headless.as_ref().and_then(|h| h.state_consents())
    }

    /// Consent-gated AEAD browser state export (`browser.export_state`) on a headless tab.
    pub async fn export_browser_state(
        &self,
        thread: &ThreadId,
        tab_ref: ScreenTabRef,
        consent_id: &str,
        deadline: Instant,
    ) -> TabSend {
        let (Some(thread_key), Some(headless)) =
            (self.desktop.thread_key(thread), self.headless.as_ref())
        else {
            return TabSend::Unavailable;
        };
        headless
            .export_browser_state(&thread_key, tab_ref, consent_id, deadline)
            .await
    }

    /// Consent-gated AEAD browser state import (`browser.import_state`) on a headless tab.
    pub async fn import_browser_state(
        &self,
        thread: &ThreadId,
        tab_ref: ScreenTabRef,
        consent_id: &str,
        sealed_state: goat2_host_secrets::state_seal::SealedBrowserStateEnvelope,
        navigate_url: Option<&str>,
        deadline: Instant,
    ) -> TabSend {
        let (Some(thread_key), Some(headless)) =
            (self.desktop.thread_key(thread), self.headless.as_ref())
        else {
            return TabSend::Unavailable;
        };
        headless
            .import_browser_state(
                &thread_key,
                tab_ref,
                consent_id,
                sealed_state,
                navigate_url,
                deadline,
            )
            .await
    }

    /// Forgets a closed or stale tab entry so subsequent live-view lookups do not retry it.
    pub fn forget_live_tab(&self, thread: &ThreadId, tab_id: &str) {
        let Some(thread_key) = self.desktop.thread_key(thread) else {
            return;
        };
        let key = (thread_key.as_str().to_owned(), tab_id.to_owned());
        self.tab_owners
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .forget(&key);
    }

    /// The open tab of `thread` a person's close names: `tab_id` exactly as the relay or this port
    /// records it, or the bare id the panel and the agent's cells use for a desktop tab, whose relay
    /// id is its runtime id (`["env","thread",epoch,"<bare>"]`, popups `...:popup:<n>`).
    pub fn resolve_closable_tab(&self, thread: &ThreadId, tab_id: &str) -> Option<ScreenTabRef> {
        if let Some(found) = self.resolve_live_tab(thread, Some(tab_id)) {
            return Some(found);
        }
        let names = |recorded: &str| bare_tab_id(recorded).as_deref() == Some(tab_id);
        if self.desktop_ready() {
            let owners = self.desktop.desktop_tabs(thread);
            if let Some(entry) = owners
                .into_iter()
                .find(|entry| !entry.closed && names(entry.tab_ref.tab_id.as_str()))
            {
                return Some(entry.tab_ref);
            }
        }
        let thread_key = self.desktop.thread_key(thread)?;
        let recorded = self
            .tab_owners
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .by_tab
            .keys()
            .find(|(tk, id)| tk == thread_key.as_str() && names(id))
            .map(|(_, id)| id.clone())?;
        self.resolve_live_tab(thread, Some(&recorded))
    }

    /// True when `tab_id` (exact or bare, as [Self::resolve_closable_tab]) of `thread` is known on a
    /// browser that cannot be reached now: opened here on a detached desktop or a stopped headless
    /// browser, or still held open in the relay's records of a detached desktop. A close cannot reach
    /// it, yet it is not known to be closed.
    pub fn holds_unreachable_tab(&self, thread: &ThreadId, tab_id: &str) -> bool {
        let Some(thread_key) = self.desktop.thread_key(thread) else {
            return false;
        };
        let names =
            |recorded: &str| recorded == tab_id || bare_tab_id(recorded).as_deref() == Some(tab_id);
        if !self.desktop_ready() {
            let owners = self.desktop.desktop_tabs(thread);
            if owners
                .iter()
                .any(|entry| !entry.closed && names(entry.tab_ref.tab_id.as_str()))
            {
                return true;
            }
        }
        let owners = self.tab_owners.lock().unwrap_or_else(|e| e.into_inner());
        owners
            .by_tab
            .iter()
            .filter(|((tk, id), _)| tk == thread_key.as_str() && names(id))
            .any(|(_, record)| match record.backend {
                TabBackend::Desktop => !self.desktop_ready(),
                TabBackend::Headless => self.headless.as_ref().is_none_or(|h| h.is_closed()),
            })
    }
}

/// Sends to the headless browser. Every tab there is the thread's own, so claiming one only selects it, after
/// the same address checks.
async fn send_headless(
    headless: &HeadlessBrowser,
    thread_key: &ScreenRelayThreadKey,
    request: ScreenTabRequest,
    deadline: Instant,
    upload_roots: &[PathBuf],
) -> TabSend {
    let ScreenTabRequest::ClaimExternalTab {
        tab_id,
        expected_origin,
        expected_url,
        ..
    } = request
    else {
        return headless
            .send_with_upload_roots(thread_key, request, deadline, upload_roots)
            .await;
    };
    let select = ScreenTabRequest::SelectTab {
        tab_id: Some(tab_id),
        url: None,
        mention_id: None,
        identity: None,
    };
    let sent = headless
        .send_with_upload_roots(thread_key, select, deadline, upload_roots)
        .await;
    let TabSend::Answered(ScreenTabOutcome::Ok { value, .. }) = &sent else {
        return sent;
    };
    let shown = value
        .as_ref()
        .and_then(|v| v.as_value()["url"].as_str())
        .unwrap_or_default();
    let origin = |raw: &str| url::Url::parse(raw).ok().map(|u| u.origin());
    let moved = expected_url.is_some_and(|url| url.as_str() != shown)
        || expected_origin.is_some_and(|url| origin(url.as_str()) != origin(shown));
    if moved {
        return TabSend::Answered(ScreenTabOutcome::Refused {
            reason: ScreenTabRefusalReason::StaleTabMention,
            receipt: None,
            diagnostic: None,
        });
    }
    sent
}

/// The entries of a listing's answer.
pub(crate) fn listed_tabs(sent: &TabSend) -> Vec<Value> {
    match sent {
        TabSend::Answered(ScreenTabOutcome::Ok {
            value: Some(value), ..
        }) => value.as_value()["tabs"]
            .as_array()
            .cloned()
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// Writes `key: tag` on every entry of a listing that has none.
pub(crate) fn tag_tabs(sent: &mut TabSend, key: &str, tag: &str) {
    let TabSend::Answered(ScreenTabOutcome::Ok {
        value: Some(value), ..
    }) = sent
    else {
        return;
    };
    let mut tagged = value.as_value().clone();
    let Some(tabs) = tagged.get_mut("tabs").and_then(Value::as_array_mut) else {
        return;
    };
    for tab in tabs.iter_mut().filter_map(Value::as_object_mut) {
        tab.entry(key).or_insert_with(|| json!(tag));
    }
    if let Some(tagged) = ScreenRelayValue::new(tagged) {
        *value = tagged;
    }
}

/// The listing with more entries. A listing that failed stays the answer when there are none to add; one past the
/// answer's size limit is refused, never cut without saying so.
pub(crate) fn append_tabs(sent: TabSend, more: Vec<Value>) -> TabSend {
    if more.is_empty() {
        return sent;
    }
    let mut listed = match &sent {
        TabSend::Answered(ScreenTabOutcome::Ok {
            value: Some(value), ..
        }) => value.as_value().clone(),
        _ => json!({}),
    };
    if !listed.is_object() {
        listed = json!({});
    }
    let mut tabs = listed["tabs"].as_array().cloned().unwrap_or_default();
    tabs.extend(more);
    listed["tabs"] = Value::Array(tabs);
    TabSend::Answered(match ScreenRelayValue::new(listed) {
        Some(value) => ScreenTabOutcome::Ok {
            tab_ref: None,
            value: Some(value),
            truncated: false,
            receipt: None,
        },
        None => ScreenTabOutcome::Refused {
            reason: ScreenTabRefusalReason::Unavailable,
            receipt: None,
            diagnostic: None,
        },
    })
}

/// A desktop tab's bare id inside its relay runtime id (the agent's cells and the panel use it).
fn bare_tab_id(recorded: &str) -> Option<String> {
    crate::screen::supervisor::clean_tab_id(Some(recorded))
}

impl FallbackTabPort {
    /// Sends to the desktop. A select that answers an @tab mention becomes a claim: the mention is the person's
    /// consent, and only a claim may borrow a tab they opened. A desktop too old to claim gets the select.
    async fn send_desktop(
        &self,
        thread: &ThreadId,
        request: ScreenTabRequest,
        deadline: Instant,
    ) -> TabSend {
        if let ScreenTabRequest::SelectTab {
            tab_id: Some(tab_id),
            mention_id: Some(mention_id),
            ..
        } = &request
        {
            let claim = ScreenTabRequest::ClaimExternalTab {
                engine: goat2_contracts::BrowserEngine::Builtin,
                tab_id: tab_id.clone(),
                profile: None,
                expected_origin: None,
                expected_url: None,
                mention_id: Some(mention_id.clone()),
            };
            let sent = self.desktop.send(thread, claim, deadline).await;
            if !matches!(
                sent,
                TabSend::Answered(ScreenTabOutcome::Refused {
                    reason: ScreenTabRefusalReason::UnsupportedOp,
                    ..
                })
            ) {
                return sent;
            }
        }
        self.desktop.send(thread, request, deadline).await
    }

    /// A person closed a tab this host no longer resolves (exact or bare id, as [Self::resolve_closable_tab]).
    pub fn note_tab_gone(&self, thread: &ThreadId, tab_id: &str) {
        self.desktop.announce_closed(thread, |recorded| {
            recorded == tab_id || bare_tab_id(recorded).as_deref() == Some(tab_id)
        });
    }

    /// Subscribes to desktop tab owner/close events for immediate live-view gate fencing.
    pub fn subscribe_desktop_owners(
        &self,
    ) -> tokio::sync::broadcast::Receiver<crate::screen::relay::TabOwner> {
        self.desktop.subscribe_owners()
    }

    /// Registers the browser live-frames synchronous gate signal on the desktop [TabRelay].
    pub fn set_live_frames_signal(&self, signal: Arc<crate::screen::live_frames::LiveStateSignal>) {
        self.desktop.set_live_frames_signal(signal);
    }

    pub fn set_surface_icon_store(&self, store: crate::screen::supervisor::SurfaceIconStoreFn) {
        self.desktop.set_surface_icon_store(store);
    }
}

#[async_trait]
impl TabPort for FallbackTabPort {
    fn enabled(&self) -> bool {
        self.desktop.serves() || self.headless.is_some()
    }

    fn unavailable_reason(&self) -> Option<super::super::relay::TabUnavailableReason> {
        use super::super::relay::TabUnavailableReason;
        if self.desktop_ready() {
            return None;
        }
        match self.headless.as_ref().map(|h| h.readiness()) {
            Some(HeadlessReadiness::BrowserNotInstalled) => {
                Some(TabUnavailableReason::BrowserNotInstalled)
            }
            Some(HeadlessReadiness::Unavailable) => Some(TabUnavailableReason::HelperUnavailable),
            Some(HeadlessReadiness::Ready) | None => None,
        }
    }

    fn browser_install_note(&self) -> Option<super::super::relay::BrowserInstallNote> {
        if self.desktop_ready() {
            return None;
        }
        self.headless
            .as_ref()
            .and_then(|h| h.browser_install_note())
    }

    fn thread_key(&self, thread: &ThreadId) -> Option<ScreenRelayThreadKey> {
        self.desktop.thread_key(thread)
    }

    fn backend_of(&self, thread: &ThreadId, tab_id: Option<&str>) -> Option<EngineBackend> {
        let thread_key = self.desktop.thread_key(thread)?;
        let recorded = tab_id.and_then(|id| {
            self.tab_owners
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .named(thread_key.as_str(), id)
        });
        match recorded {
            Some(backend) => Some(backend.contract()),
            None if self.desktop_ready() => Some(EngineBackend::Desktop),
            None => self.headless.is_some().then_some(EngineBackend::Headless),
        }
    }

    fn finish_run(&self, thread: &ThreadId, run_id: &str) -> Option<ScreenRelayRequestId> {
        self.desktop.finish_run(thread, run_id)
    }

    async fn release_claims(&self, thread: &ThreadId, through: ScreenRelayRequestId) {
        self.desktop.release_claims(thread, through).await;
    }

    fn favicon_hash_for_tab(&self, thread: &ThreadId, tab_id: &str, url: &str) -> Option<String> {
        // Only desktop tabs report favicons; the headless browser sends none.
        self.desktop.favicon_hash_for_tab(thread, tab_id, url)
    }

    fn take_last_fill_diagnostics(
        &self,
        thread: &ThreadId,
        tab_id: &str,
    ) -> Option<(
        Option<crate::screen::auth_diagnostics::LocatorError>,
        Option<crate::screen::auth_diagnostics::SubmissionDiagnostics>,
    )> {
        let thread_key = self.desktop.thread_key(thread)?;
        self.headless
            .as_ref()
            .and_then(|h| h.take_last_fill_diagnostics(thread_key.as_str(), tab_id))
            .or_else(|| self.desktop.take_last_fill_diagnostics(thread, tab_id))
    }

    async fn send(
        &self,
        thread: &ThreadId,
        request: ScreenTabRequest,
        deadline: Instant,
    ) -> TabSend {
        self.send_with_upload_roots(thread, request, deadline, &[])
            .await
    }

    async fn send_with_upload_roots(
        &self,
        thread: &ThreadId,
        request: ScreenTabRequest,
        deadline: Instant,
        upload_roots: &[PathBuf],
    ) -> TabSend {
        let Some(thread_key) = self.desktop.thread_key(thread) else {
            return TabSend::Unavailable;
        };
        let target_tab = request_tab_owned(&request).map(|tab| {
            (
                tab.thread_id.as_str().to_owned(),
                tab.tab_id.as_str().to_owned(),
            )
        });
        // Cross-thread tab refs are refused before anything leaves the host.
        if let Some((ref tab_thread, _)) = target_tab
            && tab_thread != thread_key.as_str()
        {
            return TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::NotOwner,
                receipt: None,
                diagnostic: None,
            });
        }
        let note = self.list_note(thread, &request);
        let is_close = matches!(request, ScreenTabRequest::Close { .. });
        let tracks_tab = matches!(
            request,
            ScreenTabRequest::Open { .. }
                | ScreenTabRequest::OpenWithProfile { .. }
                | ScreenTabRequest::SelectTab { .. }
                | ScreenTabRequest::ClaimExternalTab { .. }
        );
        // A tab the headless browser opened stays reachable there after a desktop attached.
        let named = match &request {
            ScreenTabRequest::SelectTab {
                tab_id: Some(id), ..
            }
            | ScreenTabRequest::ClaimExternalTab { tab_id: id, .. } => self
                .tab_owners
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .named(thread_key.as_str(), id.as_str()),
            _ => None,
        };

        let backend = if let Some(ref key) = target_tab {
            let owner = self
                .tab_owners
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(key);
            match owner {
                Some(TabBackend::Desktop) => {
                    if self.desktop_ready() {
                        TabBackend::Desktop
                    } else {
                        return TabSend::Answered(ScreenTabOutcome::Refused {
                            reason: ScreenTabRefusalReason::Disconnected,
                            receipt: None,
                            diagnostic: None,
                        });
                    }
                }
                Some(TabBackend::Headless) => {
                    if self.headless.as_ref().is_some_and(|h| !h.is_closed()) {
                        TabBackend::Headless
                    } else {
                        return TabSend::Answered(ScreenTabOutcome::Refused {
                            reason: ScreenTabRefusalReason::Disconnected,
                            receipt: None,
                            diagnostic: None,
                        });
                    }
                }
                None => {
                    let listed =
                        request_tab(&request).and_then(|tab| self.desktop.listed_as_headless(tab));
                    if listed == Some(true) && self.headless.is_some() {
                        TabBackend::Headless
                    } else if self.desktop_ready() {
                        TabBackend::Desktop
                    } else if self.headless.is_some() {
                        TabBackend::Headless
                    } else {
                        return TabSend::Unavailable;
                    }
                }
            }
        } else if named == Some(TabBackend::Headless)
            && self.headless.as_ref().is_some_and(|h| !h.is_closed())
        {
            TabBackend::Headless
        } else if self.desktop_ready() {
            TabBackend::Desktop
        } else if self.headless.is_some() {
            TabBackend::Headless
        } else {
            return TabSend::Unavailable;
        };

        // The headless browser has no named browser profiles: a profile tab never falls back to its default profile. An
        // incognito tab goes through: the headless browser opens it in its own throwaway context.
        if matches!(backend, TabBackend::Headless)
            && matches!(&request, ScreenTabRequest::OpenWithProfile { profile, .. } if profile.incognito != Some(true))
        {
            return TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::UnsupportedOp,
                receipt: None,
                diagnostic: None,
            });
        }
        // Never send under a policy older than the settings (the watch may not have woken yet). The
        // policy step is this host's own work (it may close an older desktop's agent tabs), never
        // held to the grant of the caller whose request ran it.
        crate::screen::admission::host_owned(self.apply_browser_policy()).await;
        let lists = matches!(request, ScreenTabRequest::ListTabs {});
        let mut sent = match (backend, &self.headless) {
            (TabBackend::Desktop, _) => self.send_desktop(thread, request, deadline).await,
            (TabBackend::Headless, Some(headless)) => {
                send_headless(headless, &thread_key, request, deadline, upload_roots).await
            }
            (TabBackend::Headless, None) => return TabSend::Unavailable,
        };
        if lists {
            tag_tabs(&mut sent, "backend", backend.contract().as_str());
            // Tabs opened headless before the desktop attached are still open.
            if backend == TabBackend::Desktop
                && let Some(headless) = self.headless.as_ref().filter(|h| !h.is_closed())
                && self
                    .tab_owners
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .holds(thread_key.as_str(), TabBackend::Headless)
            {
                let mut more = headless
                    .send_with_upload_roots(
                        &thread_key,
                        ScreenTabRequest::ListTabs {},
                        deadline,
                        &[],
                    )
                    .await;
                tag_tabs(&mut more, "backend", EngineBackend::Headless.as_str());
                sent = append_tabs(sent, listed_tabs(&more));
            }
        }

        if let TabSend::Answered(ScreenTabOutcome::Ok { ref tab_ref, .. }) = sent {
            if tracks_tab && let Some(r) = tab_ref {
                self.tab_owners
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .record(
                        r.thread_id.as_str().to_owned(),
                        r.tab_id.as_str().to_owned(),
                        backend,
                        r.generation,
                    );
            }
            if is_close && let Some(ref key) = target_tab {
                self.tab_owners
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .forget(key);
            }
        }
        self.note_answer(thread, &thread_key, backend, note, &sent, deadline)
            .await;

        sent
    }
}

#[cfg(test)]
#[path = "fallback_live_tab_tests.rs"]
mod live_tab_tests;
