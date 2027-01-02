//! The public [HeadlessBrowser]: readiness, first-use install, policy and calls, served by the direct CDP
//! backend.

use super::*;
use crate::direct_cdp::ops_live::cast::CastFeed;
use crate::direct_cdp::{DirectCdpConfig, DirectCdpTabPort};
use goat2_contracts::screen_relay::ScreenBrowserPolicy;

/// The host's headless agent browser: Chromium driven over CDP from Rust ([DirectCdpTabPort]). No browser
/// process starts until the first tab is opened.
pub struct HeadlessBrowser {
    pub(super) inner: Arc<Inner>,
}

impl std::fmt::Debug for HeadlessBrowser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeadlessBrowser")
            .field("readiness", &self.readiness())
            .finish_non_exhaustive()
    }
}

/// What serves the calls.
pub(super) enum Backend {
    Direct(DirectCdpTabPort),
    /// In-process answers for the routing and install tests (scripted.rs).
    #[cfg(test)]
    Scripted(super::scripted::Scripted),
}

pub(super) struct Inner {
    pub(super) config: HeadlessBrowserConfig,
    pub(super) closed: AtomicBool,
    /// The one-time headless browser install on first use (lazy_install.rs).
    pub(super) lazy_install: LazyInstall,
    pub(super) backend: Backend,
}

impl HeadlessBrowser {
    /// The headless browser of `config`; the browser is found (or installed once) on the first open.
    pub fn new(config: HeadlessBrowserConfig) -> Self {
        let direct = DirectCdpTabPort::new(DirectCdpConfig::for_host(
            config.executable_path.clone(),
            config.chrome_headless_shell_dir.clone(),
        ));
        Self::build(config, Backend::Direct(direct))
    }

    #[cfg(test)]
    pub(super) fn scripted(config: HeadlessBrowserConfig) -> Self {
        Self::build(
            config,
            Backend::Scripted(super::scripted::Scripted::default()),
        )
    }

    fn build(config: HeadlessBrowserConfig, backend: Backend) -> Self {
        Self {
            inner: Arc::new(Inner {
                config,
                closed: AtomicBool::new(false),
                lazy_install: LazyInstall::new(),
                backend,
            }),
        }
    }

    /// Installs a new agent browser policy (Track 6A-2): every request, connection and redirect reads it from
    /// then on, and open tabs it no longer allows are closed at once.
    pub async fn set_browser_policy(&self, policy: ScreenBrowserPolicy) {
        match &self.inner.backend {
            Backend::Direct(direct) => direct.set_browser_policy(policy).await,
            #[cfg(test)]
            Backend::Scripted(scripted) => scripted.set_browser_policy(policy),
        }
    }

    /// Returns whether [Self::shutdown] has permanently closed this browser.
    pub fn is_closed(&self) -> bool {
        self.inner.closed.load(Ordering::SeqCst)
    }

    /// Fast synchronous readiness check for truthful `tabs_ready` reporting: `Unavailable` once shut down,
    /// otherwise whether a browser is installed (checked on disk each time, so a browser installed later is
    /// picked up without restarting the host).
    pub fn readiness(&self) -> HeadlessReadiness {
        if self.is_closed() {
            return HeadlessReadiness::Unavailable;
        }
        match &self.inner.backend {
            Backend::Direct(direct) => direct.readiness(),
            #[cfg(test)]
            Backend::Scripted(_) => {
                if self.inner.browser_present() {
                    HeadlessReadiness::Ready
                } else {
                    HeadlessReadiness::BrowserNotInstalled
                }
            }
        }
    }

    /// The moving picture of a tab this browser holds (ops_live/cast.rs).
    async fn live_cast(&self, tab: &ScreenTabRef, width: u32) -> Option<CastFeed> {
        match &self.inner.backend {
            Backend::Direct(direct) => direct.live_cast(tab, width).await,
            #[cfg(test)]
            Backend::Scripted(_) => None,
        }
    }

    /// Sends one tab request to the headless browser.
    pub async fn send(
        &self,
        thread_key: &ScreenRelayThreadKey,
        request: ScreenTabRequest,
        deadline: Instant,
    ) -> TabSend {
        self.send_with_upload_roots(thread_key, request, deadline, &[])
            .await
    }

    /// Sends one tab request with the authorized local upload roots (re-verified by the backend).
    pub async fn send_with_upload_roots(
        &self,
        thread_key: &ScreenRelayThreadKey,
        request: ScreenTabRequest,
        deadline: Instant,
        upload_roots: &[PathBuf],
    ) -> TabSend {
        if self.is_closed() {
            return TabSend::Unavailable;
        }
        if Instant::now() >= deadline {
            return TabSend::NotSent;
        }
        // First use on a host without a browser: install GOAT's headless browser once, then open.
        if matches!(request, ScreenTabRequest::Open { .. })
            && matches!(
                self.inner.ensure_browser(deadline).await,
                EnsureBrowser::Missing
            )
        {
            return TabSend::Unavailable;
        }
        match &self.inner.backend {
            Backend::Direct(direct) => {
                direct
                    .send(thread_key, request, deadline, upload_roots)
                    .await
            }
            #[cfg(test)]
            Backend::Scripted(scripted) => scripted.send(&self.inner.config, thread_key, request),
        }
    }

    /// Live per-session origin grant table for headless Chromium tabs (no browser restart).
    pub fn origin_grants(&self) -> Option<&crate::direct_cdp::origin_grants::OriginGrantTable> {
        match &self.inner.backend {
            Backend::Direct(direct) => Some(direct.origin_grants()),
            #[cfg(test)]
            Backend::Scripted(_) => None,
        }
    }

    /// Trusted host-owned registry of explicit browser state handoff consents.
    pub fn state_consents(
        &self,
    ) -> Option<&crate::direct_cdp::state_handoff::StateHandoffConsentRegistry> {
        match &self.inner.backend {
            Backend::Direct(direct) => Some(direct.state_consents()),
            #[cfg(test)]
            Backend::Scripted(_) => None,
        }
    }

    /// AEAD sealing key for headless browser state handoff.
    pub fn state_seal_key_arc(
        &self,
    ) -> Option<Arc<goat2_host_secrets::state_seal::StateSealKey>> {
        match &self.inner.backend {
            Backend::Direct(direct) => direct.state_seal_key_arc(),
            #[cfg(test)]
            Backend::Scripted(_) => None,
        }
    }

    /// Consent-gated AEAD browser state export (`browser.export_state`) on a headless tab.
    pub async fn export_browser_state(
        &self,
        thread_key: &ScreenRelayThreadKey,
        tab_ref: ScreenTabRef,
        consent_id: &str,
        deadline: Instant,
    ) -> TabSend {
        if self.is_closed() {
            return TabSend::Unavailable;
        }
        match &self.inner.backend {
            Backend::Direct(direct) => {
                direct
                    .export_browser_state(thread_key, tab_ref, consent_id, deadline)
                    .await
            }
            #[cfg(test)]
            Backend::Scripted(_) => TabSend::Unavailable,
        }
    }

    /// Consent-gated AEAD browser state import (`browser.import_state`) on a headless tab.
    pub async fn import_browser_state(
        &self,
        thread_key: &ScreenRelayThreadKey,
        tab_ref: ScreenTabRef,
        consent_id: &str,
        sealed_state: goat2_host_secrets::state_seal::SealedBrowserStateEnvelope,
        navigate_url: Option<&str>,
        deadline: Instant,
    ) -> TabSend {
        if self.is_closed() {
            return TabSend::Unavailable;
        }
        match &self.inner.backend {
            Backend::Direct(direct) => {
                direct
                    .import_browser_state(
                        thread_key,
                        tab_ref,
                        consent_id,
                        sealed_state,
                        navigate_url,
                        deadline,
                    )
                    .await
            }
            #[cfg(test)]
            Backend::Scripted(_) => TabSend::Unavailable,
        }
    }

    /// Consumes the granular non-secret `locator_error` and `submission_diagnostics` captured from
    /// the last credential fill on `(thread_key, tab_id)`.
    pub fn take_last_fill_diagnostics(
        &self,
        thread_key: &str,
        tab_id: &str,
    ) -> Option<(
        Option<crate::screen::auth_diagnostics::LocatorError>,
        Option<crate::screen::auth_diagnostics::SubmissionDiagnostics>,
    )> {
        match &self.inner.backend {
            Backend::Direct(direct) => direct.take_last_fill_diagnostics(thread_key, tab_id),
            #[cfg(test)]
            Backend::Scripted(_) => None,
        }
    }

    /// Closes every tab and the browser, and permanently closes this client so no later request starts
    /// a browser again.
    pub async fn shutdown(&self) {
        self.inner.closed.store(true, Ordering::SeqCst);
        match &self.inner.backend {
            Backend::Direct(direct) => direct.shutdown().await,
            #[cfg(test)]
            Backend::Scripted(_) => {}
        }
    }

    /// The scripted backend's call count (tests prove a request never reached the headless browser).
    #[cfg(test)]
    pub(super) fn scripted_calls(&self) -> usize {
        match &self.inner.backend {
            Backend::Scripted(scripted) => scripted.calls(),
            Backend::Direct(_) => 0,
        }
    }

    /// A tab the scripted backend opened by itself (a popup).
    #[cfg(test)]
    pub(super) fn scripted_add_tab(&self, thread_key: &str, tab_id: &str) {
        if let Backend::Scripted(scripted) = &self.inner.backend {
            scripted.add_tab(thread_key, tab_id);
        }
    }

    /// A tab of the scripted backend closes by itself.
    #[cfg(test)]
    pub(super) fn scripted_drop_tab(&self, tab_id: &str) {
        if let Backend::Scripted(scripted) = &self.inner.backend {
            scripted.drop_tab(tab_id);
        }
    }

    /// The policy the scripted backend last received.
    #[cfg(test)]
    pub(super) fn scripted_policy(&self) -> Option<ScreenBrowserPolicy> {
        match &self.inner.backend {
            Backend::Scripted(scripted) => scripted.policy(),
            Backend::Direct(_) => None,
        }
    }
}

impl FallbackTabPort {
    /// The moving picture of a headless tab of `thread`, under the policy of now. None for every other tab.
    pub(crate) async fn live_cast(
        &self,
        thread: &ThreadId,
        tab: &ScreenTabRef,
        width: u32,
    ) -> Option<CastFeed> {
        let headless = self.headless.as_ref().filter(|h| !h.is_closed())?;
        if self.desktop.thread_key(thread)?.as_str() != tab.thread_id.as_str() {
            return None;
        }
        crate::screen::admission::host_owned(self.apply_browser_policy()).await;
        headless.live_cast(tab, width).await
    }
}
