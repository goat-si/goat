//! One-time `chrome-headless-shell` install on first use of the headless browser helper.
//!
//! When a tab is opened through the helper and the host finds no explicit, system or cached browser, the client
//! asks the host's installer (goat2-host wires `html_render::browser_install::ensure_headless_shell`, the
//! SHA-256-checked download into `<data_dir>/tools/chrome-headless-shell`) once, waits for it while the call's
//! deadline allows, then lets the helper start; the helper scans that cache root itself. Concurrent calls share
//! one install, the install outlives a call that stops waiting, and a failure is reported with its reason and
//! not retried for [FAILURE_BACKOFF].

use super::*;
use crate::screen::relay::BrowserInstallNote;
use std::future::Future;
use std::pin::Pin;

/// Installs GOAT's pinned headless browser and returns its executable, or why it could not.
pub type BrowserInstallFn =
    Arc<dyn Fn() -> Pin<Box<dyn Future<Output = Result<PathBuf, String>> + Send>> + Send + Sync>;

/// A failed install is reported as is, without a new download, for this long.
pub(super) const FAILURE_BACKOFF: Duration = Duration::from_secs(60);
/// Time a call keeps after the install for the helper to start and open the tab.
pub(super) const LAUNCH_RESERVE: Duration = Duration::from_secs(5);

type InstallResult = Option<Result<(), String>>;

enum InstallState {
    Idle,
    Running(watch::Receiver<InstallResult>),
    Failed { at: Instant, error: String },
}

pub(super) struct LazyInstall {
    installer: OnceLock<BrowserInstallFn>,
    state: Mutex<InstallState>,
    #[cfg(test)]
    hide_system_browsers: AtomicBool,
}

impl LazyInstall {
    pub(super) fn new() -> Self {
        Self {
            installer: OnceLock::new(),
            state: Mutex::new(InstallState::Idle),
            #[cfg(test)]
            hide_system_browsers: AtomicBool::new(false),
        }
    }
}

/// Whether a call may go on to the helper.
pub(super) enum EnsureBrowser {
    /// A browser is there (or was just installed).
    Present,
    /// No installer is wired or an explicit executable is configured: the helper answers for itself.
    Unmanaged,
    /// The install is still running or failed: refuse with [BrowserHelperClient::browser_install_note].
    Missing,
}

impl Inner {
    pub(super) fn browser_present(&self) -> bool {
        #[cfg(test)]
        if self
            .lazy_install
            .hide_system_browsers
            .load(Ordering::SeqCst)
        {
            return self.config.has_explicit_or_cached_browser();
        }
        self.config.has_browser_binary()
    }

    /// Makes sure a browser is there before the helper opens a tab: present already, or installed now (waiting at
    /// most until `deadline` less [LAUNCH_RESERVE]). An explicit `GOAT2_BROWSER_HELPER_EXECUTABLE` is never
    /// replaced by a download.
    pub(super) async fn ensure_browser(self: &Arc<Self>, deadline: Instant) -> EnsureBrowser {
        if self.browser_present() {
            return EnsureBrowser::Present;
        }
        let Some(installer) = self.lazy_install.installer.get().cloned() else {
            return EnsureBrowser::Unmanaged;
        };
        if self.config.executable_path.is_some() {
            return EnsureBrowser::Unmanaged;
        }
        let mut receiver = {
            let mut state = self
                .lazy_install
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match &*state {
                InstallState::Running(receiver) => receiver.clone(),
                InstallState::Failed { at, .. } if at.elapsed() < FAILURE_BACKOFF => {
                    return EnsureBrowser::Missing;
                }
                InstallState::Idle | InstallState::Failed { .. } => {
                    let (done, receiver) = watch::channel(None);
                    *state = InstallState::Running(receiver.clone());
                    let owner = Arc::downgrade(self);
                    tokio::spawn(async move {
                        let result = installer().await.map(|_| ());
                        if let Some(inner) = owner.upgrade() {
                            inner.finish_install(&result);
                        }
                        let _ = done.send(Some(result));
                    });
                    receiver
                }
            }
        };
        let wait_until = deadline
            .checked_sub(LAUNCH_RESERVE)
            .unwrap_or_else(Instant::now);
        match tokio::time::timeout_at(wait_until, receiver.wait_for(Option::is_some)).await {
            Ok(Ok(result)) if matches!(*result, Some(Ok(()))) => EnsureBrowser::Present,
            _ => EnsureBrowser::Missing,
        }
    }

    fn finish_install(&self, result: &Result<(), String>) {
        let mut state = self
            .lazy_install
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *state = match result {
            Ok(()) => InstallState::Idle,
            Err(error) => InstallState::Failed {
                at: Instant::now(),
                error: error.clone(),
            },
        };
        drop(state);
        if result.is_ok() {
            // Probe the disk again on the next readiness check: the browser is there now.
            let mut cache = self.browser_probe.lock().unwrap_or_else(|e| e.into_inner());
            cache.readiness = None;
            cache.verified = false;
        }
    }
}

impl BrowserHelperClient {
    /// Lets the client install GOAT's headless browser on first use (set once; later calls are ignored).
    pub fn set_browser_installer(&self, installer: BrowserInstallFn) {
        let _ = self.inner.lazy_install.installer.set(installer);
    }

    /// [Self::set_browser_installer] when `installer` is given.
    pub fn with_browser_installer(self, installer: Option<BrowserInstallFn>) -> Self {
        if let Some(installer) = installer {
            self.set_browser_installer(installer);
        }
        self
    }

    /// The running or failed browser install, for the `browser_not_installed` refusal.
    pub fn browser_install_note(&self) -> Option<BrowserInstallNote> {
        let state = self
            .inner
            .lazy_install
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        match &*state {
            InstallState::Idle => None,
            InstallState::Running(_) => Some(BrowserInstallNote::Installing),
            InstallState::Failed { error, .. } => Some(BrowserInstallNote::Failed(error.clone())),
        }
    }

    #[cfg(test)]
    pub(super) fn hide_system_browsers_for_test(&self) {
        self.inner
            .lazy_install
            .hide_system_browsers
            .store(true, Ordering::SeqCst);
    }
}
