//! [HeadlessBrowserConfig], read from the environment and the data directory, and [HeadlessReadiness].

use super::*;

/// Trusted host configuration of the headless browser.
#[derive(Clone, Debug, Default)]
pub struct HeadlessBrowserConfig {
    /// An explicit browser (`GOAT2_BROWSER_HELPER_EXECUTABLE`); never replaced by a download.
    pub executable_path: Option<PathBuf>,
    /// GOAT's `chrome-headless-shell` cache root.
    pub chrome_headless_shell_dir: Option<PathBuf>,
}

impl HeadlessBrowserConfig {
    /// The headless browser a real host runs, with the data directory's cache root; `None` when
    /// `GOAT2_BROWSER_HELPER=0` switches it off.
    pub fn for_host(data_dir: &Path) -> Option<Self> {
        Self::from_vars(
            std::env::var_os(ENV_HEADLESS_BROWSER).as_deref(),
            std::env::var_os(ENV_BROWSER_EXECUTABLE),
            std::env::var_os(ENV_CHROME_HEADLESS_SHELL_DIR),
            data_dir,
        )
    }

    pub(crate) fn from_vars(
        switch: Option<&OsStr>,
        executable: Option<std::ffi::OsString>,
        cache_dir: Option<std::ffi::OsString>,
        data_dir: &Path,
    ) -> Option<Self> {
        if switch == Some(OsStr::new("0")) {
            return None;
        }
        let config = Self {
            executable_path: executable.filter(|v| !v.is_empty()).map(PathBuf::from),
            chrome_headless_shell_dir: cache_dir.filter(|v| !v.is_empty()).map(PathBuf::from),
        };
        Some(config.with_default_data_dir(data_dir))
    }

    /// Sets the fallback `<data_dir>/tools/chrome-headless-shell` cache root when not already set.
    pub fn with_default_data_dir(mut self, data_dir: &Path) -> Self {
        // The first root html.preview installs into (goat2_host_kit::chromium::cache_roots), made absolute
        // so a relative override resolves the same way everywhere.
        let root = self
            .chrome_headless_shell_dir
            .take()
            .unwrap_or_else(|| goat2_host_kit::chromium::default_cache_root(data_dir));
        self.chrome_headless_shell_dir = Some(goat2_host_kit::chromium::absolute(&root));
        self
    }

    /// The browser the direct backend would run ([crate::direct_cdp::process::resolve_browser]).
    pub(super) fn browser(&self) -> Option<PathBuf> {
        crate::direct_cdp::process::resolve_browser(
            self.executable_path.as_deref(),
            self.chrome_headless_shell_dir.as_deref(),
        )
    }

    /// [Self::browser] without the system and Playwright locations: the explicit executable or the GOAT cache
    /// only (tests on machines that have Chrome installed).
    #[cfg(test)]
    pub(super) fn explicit_or_cached_browser(&self) -> Option<PathBuf> {
        if let Some(path) = &self.executable_path {
            return path.is_file().then(|| path.clone());
        }
        let root = self.chrome_headless_shell_dir.as_deref()?;
        goat2_host_kit::chromium::current_shell_platform()
            .and_then(|platform| goat2_host_kit::chromium::cached_shell(root, platform))
    }
}

/// Readiness of the headless browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadlessReadiness {
    Ready,
    BrowserNotInstalled,
    /// Shut down (or switched off).
    Unavailable,
}
