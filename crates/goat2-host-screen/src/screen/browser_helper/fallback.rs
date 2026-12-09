//! Desktop-first [FallbackTabPort] with per-tab backend affinity.

use super::*;

pub(super) fn request_tab(request: &ScreenTabRequest) -> Option<&ScreenTabRef> {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TabBackend {
    Desktop,
    Helper,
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

impl TabOwners {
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

    pub(super) fn resolve_for_thread(
        &self,
        thread_key: &str,
        tab_id: Option<&str>,
    ) -> Option<(String, TabOwnerRecord)> {
        if let Some(wanted) = tab_id {
            let key = (thread_key.to_owned(), wanted.to_owned());
            return self.by_tab.get(&key).copied().map(|rec| (key.1, rec));
        }
        self.by_tab
            .iter()
            .filter(|((tk, _), _)| tk == thread_key)
            .max_by_key(|(_, rec)| rec.seq)
            .map(|((_, tid), rec)| (tid.clone(), *rec))
    }
}

/// Desktop-first [TabPort] that falls back to a headless [BrowserHelperClient] when no desktop
/// relay is attached, preserving per-tab backend affinity so a tab opened on one backend is
/// never silently routed to the other.
pub struct FallbackTabPort {
    pub(super) desktop: Arc<TabRelay>,
    pub(super) helper: Option<Arc<BrowserHelperClient>>,
    pub(super) tab_owners: Mutex<TabOwners>,
}

impl std::fmt::Debug for FallbackTabPort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FallbackTabPort")
            .field("desktop_ready", &self.desktop_ready())
            .field("helper_configured", &self.helper.is_some())
            .finish()
    }
}

impl FallbackTabPort {
    pub fn new(desktop: Arc<TabRelay>, helper: Option<Arc<BrowserHelperClient>>) -> Self {
        Self {
            desktop,
            helper,
            tab_owners: Mutex::new(TabOwners::default()),
        }
    }

    pub fn desktop_ready(&self) -> bool {
        self.desktop.serves() && self.desktop.is_attached()
    }

    pub fn helper_ready(&self) -> bool {
        self.helper
            .as_ref()
            .is_some_and(|h| h.readiness() == BrowserHelperReadiness::Ready)
    }

    pub fn tabs_ready(&self) -> bool {
        self.desktop_ready() || self.helper_ready()
    }

    pub fn availability_json(&self) -> Value {
        if self.tabs_ready() {
            json!({"kind": "tab", "available": true})
        } else if !self.desktop_ready()
            && self
                .helper
                .as_ref()
                .is_some_and(|h| h.readiness() == BrowserHelperReadiness::BrowserNotInstalled)
        {
            json!({"kind": "tab", "available": false, "reason": "browser_not_installed"})
        } else {
            json!({"kind": "tab", "available": false, "reason": "helper_unavailable"})
        }
    }

    pub async fn shutdown(&self) {
        if let Some(helper) = &self.helper {
            helper.shutdown().await;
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
            let (owners, _) = self.desktop.watch_owners(thread);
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
        let found = self
            .tab_owners
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .resolve_for_thread(thread_key.as_str(), tab_id)?;
        let (resolved_tab_id, record) = found;
        match record.backend {
            TabBackend::Desktop if !self.desktop_ready() => return None,
            TabBackend::Helper if self.helper.as_ref().is_none_or(|h| h.is_closed()) => {
                return None;
            }
            _ => {}
        }
        let parsed_tab_id = goat2_contracts::screen_relay::ScreenRelayTabId::new(resolved_tab_id)?;
        Some(ScreenTabRef {
            thread_id: ThreadId::new(thread_key.as_str()),
            tab_id: parsed_tab_id,
            generation: record.generation.max(1),
        })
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
        self.desktop.set_surface_icon_store(store.clone());
        if let Some(helper) = &self.helper {
            helper.set_surface_icon_store(store);
        }
    }
}

#[async_trait]
impl TabPort for FallbackTabPort {
    fn enabled(&self) -> bool {
        self.desktop.serves() || self.helper.is_some()
    }

    fn unavailable_reason(&self) -> Option<super::super::relay::TabUnavailableReason> {
        use super::super::relay::TabUnavailableReason;
        if self.desktop_ready() {
            return None;
        }
        match self.helper.as_ref().map(|h| h.readiness()) {
            Some(BrowserHelperReadiness::BrowserNotInstalled) => {
                Some(TabUnavailableReason::BrowserNotInstalled)
            }
            Some(BrowserHelperReadiness::HelperUnavailable) => {
                Some(TabUnavailableReason::HelperUnavailable)
            }
            Some(BrowserHelperReadiness::Ready) | None => None,
        }
    }

    fn thread_key(&self, thread: &ThreadId) -> Option<ScreenRelayThreadKey> {
        self.desktop.thread_key(thread)
    }

    fn favicon_hash_for_tab(&self, thread: &ThreadId, tab_id: &str, url: &str) -> Option<String> {
        self.desktop
            .favicon_hash_for_tab(thread, tab_id, url)
            .or_else(|| {
                self.helper
                    .as_deref()
                    .and_then(|h| h.favicon_hash_for_tab(tab_id, url))
            })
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
        let target_tab = request_tab(&request).map(|tab| {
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
            });
        }
        let is_close = matches!(request, ScreenTabRequest::Close { .. });
        let tracks_tab = matches!(
            request,
            ScreenTabRequest::Open { .. }
                | ScreenTabRequest::OpenWithProfile { .. }
                | ScreenTabRequest::SelectTab { .. }
        );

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
                        });
                    }
                }
                Some(TabBackend::Helper) => {
                    if self.helper.as_ref().is_some_and(|h| !h.is_closed()) {
                        TabBackend::Helper
                    } else {
                        return TabSend::Answered(ScreenTabOutcome::Refused {
                            reason: ScreenTabRefusalReason::Disconnected,
                            receipt: None,
                        });
                    }
                }
                None => {
                    if self.desktop_ready() {
                        TabBackend::Desktop
                    } else if self.helper.is_some() {
                        TabBackend::Helper
                    } else {
                        return TabSend::Unavailable;
                    }
                }
            }
        } else if self.desktop_ready() {
            TabBackend::Desktop
        } else if self.helper.is_some() {
            TabBackend::Helper
        } else {
            return TabSend::Unavailable;
        };

        // The headless helper has no credential fill ops and no browser profiles; refuse before a secret value or a
        // profile tab leaves the host (a profile tab never falls back to the helper's default profile).
        if matches!(backend, TabBackend::Helper)
            && matches!(
                request,
                ScreenTabRequest::FillSecret { .. }
                    | ScreenTabRequest::FillLogin { .. }
                    | ScreenTabRequest::FillCard { .. }
                    | ScreenTabRequest::OpenWithProfile { .. }
            )
        {
            return TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::UnsupportedOp,
                receipt: None,
            });
        }
        let sent = match backend {
            TabBackend::Desktop => self.desktop.send(thread, request, deadline).await,
            TabBackend::Helper => match &self.helper {
                Some(helper) => {
                    helper
                        .send_with_upload_roots(&thread_key, request, deadline, upload_roots)
                        .await
                }
                None => return TabSend::Unavailable,
            },
        };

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

        sent
    }
}
