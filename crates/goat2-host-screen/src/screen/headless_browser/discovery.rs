//! The Playwright browser cache scan [crate::direct_cdp::process::resolve_browser] falls back to.

use super::*;

/// The first Playwright-managed Chromium or headless shell binary in the Playwright cache folders.
pub(crate) fn playwright_chromium_in_env() -> Option<PathBuf> {
    let mut cache_dirs = Vec::new();
    if let Some(custom) = std::env::var_os("PLAYWRIGHT_BROWSERS_PATH")
        .filter(|v| !v.is_empty() && v != OsStr::new("0"))
    {
        cache_dirs.push(PathBuf::from(custom));
    } else {
        #[cfg(target_os = "macos")]
        {
            if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
                cache_dirs.push(
                    PathBuf::from(home)
                        .join("Library")
                        .join("Caches")
                        .join("ms-playwright"),
                );
            }
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
                cache_dirs.push(PathBuf::from(xdg).join("ms-playwright"));
            }
            if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
                let default = PathBuf::from(home).join(".cache").join("ms-playwright");
                if !cache_dirs.contains(&default) {
                    cache_dirs.push(default);
                }
            }
        }
        #[cfg(windows)]
        {
            if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
                cache_dirs.push(PathBuf::from(local).join("ms-playwright"));
            }
            if let Some(profile) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
                let fallback = PathBuf::from(profile)
                    .join("AppData")
                    .join("Local")
                    .join("ms-playwright");
                if !cache_dirs.contains(&fallback) {
                    cache_dirs.push(fallback);
                }
            }
        }
    }
    cache_dirs
        .iter()
        .find_map(|dir| playwright_chromium_in_dir(dir))
}

#[cfg(test)]
pub(super) fn has_playwright_chromium_in_dir(cache_dir: &Path) -> bool {
    playwright_chromium_in_dir(cache_dir).is_some()
}

fn playwright_chromium_in_dir(cache_dir: &Path) -> Option<PathBuf> {
    let Ok(entries) = std::fs::read_dir(cache_dir) else {
        return None;
    };
    #[cfg(target_os = "macos")]
    const RELATIVE_BINARIES: &[&str] = &[
        "chrome-mac/Chromium.app/Contents/MacOS/Chromium",
        "chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
        "chrome-mac-x64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
        "chrome-mac/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
        "chrome-headless-shell-mac-arm64/chrome-headless-shell",
        "chrome-headless-shell-mac-x64/chrome-headless-shell",
    ];
    #[cfg(all(unix, not(target_os = "macos")))]
    const RELATIVE_BINARIES: &[&str] = &[
        "chrome-linux/chrome",
        "chrome-linux64/chrome",
        "chrome-linux/headless_shell",
        "chrome-headless-shell-linux64/chrome-headless-shell",
    ];
    #[cfg(windows)]
    const RELATIVE_BINARIES: &[&str] = &[
        "chrome-win\\chrome.exe",
        "chrome-win64\\chrome.exe",
        "chrome-headless-shell-win64\\chrome-headless-shell.exe",
    ];

    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.starts_with("chromium-") && !name_str.starts_with("chromium_headless_shell-") {
            continue;
        }
        let root = entry.path();
        for rel in RELATIVE_BINARIES {
            let candidate = root.join(rel);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}
