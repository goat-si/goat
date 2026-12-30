//! Headless browser configuration and browser discovery: the env switch and cache root, the Playwright cache
//! scan, GOAT's verified `chrome-headless-shell` cache, and the browser process env allowlist.

use super::tests::*;
use super::*;
use std::fs;
use tempfile::TempDir;

fn cached(cache_root: &Path) -> HeadlessBrowserConfig {
    HeadlessBrowserConfig {
        executable_path: None,
        chrome_headless_shell_dir: Some(cache_root.to_path_buf()),
    }
}

#[test]
fn the_host_config_follows_the_switch_the_executable_and_the_data_dir() {
    let data = Path::new("/goat-data");
    let default_root =
        goat2_host_kit::chromium::absolute(&goat2_host_kit::chromium::default_cache_root(data));
    // GOAT2_BROWSER_HELPER=0 switches the headless browser off.
    assert!(HeadlessBrowserConfig::from_vars(Some(OsStr::new("0")), None, None, data).is_none());
    // Unset, empty or any other value: on, with the data directory's cache root and no explicit browser.
    for switch in [None, Some(OsStr::new("")), Some(OsStr::new("1"))] {
        let config =
            HeadlessBrowserConfig::from_vars(switch, Some("".into()), Some("".into()), data)
                .expect("on");
        assert_eq!(config.executable_path, None);
        assert_eq!(
            config.chrome_headless_shell_dir.as_ref(),
            Some(&default_root)
        );
    }
    // An explicit executable and cache root are kept; a relative cache root is made absolute.
    let config = HeadlessBrowserConfig::from_vars(
        None,
        Some("/opt/chrome/chrome".into()),
        Some("relative-cache".into()),
        data,
    )
    .expect("on");
    assert_eq!(
        config.executable_path.as_deref(),
        Some(Path::new("/opt/chrome/chrome"))
    );
    let root = config.chrome_headless_shell_dir.expect("cache root");
    assert!(
        root.is_absolute() && root.ends_with("relative-cache"),
        "{root:?}"
    );
}

#[test]
fn playwright_cache_probe_detects_installed_chromium() {
    let dir = TempDir::new().unwrap();
    assert!(!has_playwright_chromium_in_dir(dir.path()));
    #[cfg(target_os = "macos")]
    let bin = dir
        .path()
        .join("chromium-1234")
        .join("chrome-mac/Chromium.app/Contents/MacOS/Chromium");
    #[cfg(all(unix, not(target_os = "macos")))]
    let bin = dir.path().join("chromium-1234").join("chrome-linux/chrome");
    #[cfg(windows)]
    let bin = dir
        .path()
        .join("chromium-1234")
        .join("chrome-win\\chrome.exe");
    fs::create_dir_all(bin.parent().unwrap()).unwrap();
    fs::write(&bin, "binary").unwrap();
    assert!(has_playwright_chromium_in_dir(dir.path()));
}

#[test]
fn debug_output_never_leaks_credentials_or_sensitive_values() {
    let relay = make_relay(false);
    let cred = relay.credential_for_host_json().to_owned();
    let client = Arc::new(HeadlessBrowser::new(HeadlessBrowserConfig::default()));
    let port = FallbackTabPort::new(relay, Some(client.clone()));
    assert!(!format!("{client:?}").contains(&cred));
    assert!(!format!("{port:?}").contains(&cred));
}

#[test]
fn the_browser_env_allowlist_keeps_windows_keys_and_no_host_identity() {
    let allowed = crate::direct_cdp::process::ALLOWED_ENV_VARS;
    for key in [
        "SYSTEMROOT",
        "WINDIR",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "PROGRAMFILES",
        "PROGRAMFILES(X86)",
        "COMSPEC",
        "PATHEXT",
    ] {
        assert!(allowed.contains(&key), "missing Windows env key {key}");
    }
    for key in allowed {
        assert!(
            !key.starts_with("GOAT2_HOST") && *key != "ELECTRON_RUN_AS_NODE",
            "{key} must never reach the browser"
        );
    }
}

#[test]
fn verified_chrome_headless_shell_cache_is_detected_and_resolved_for_the_direct_backend() {
    let Some(platform) = goat2_host_kit::chromium::current_shell_platform() else {
        return;
    };
    let (platform_key, binary_name) = (platform.key, platform.binary);
    let dir = TempDir::new().expect("tempdir");
    let cache_root = dir.path().join("tools").join("chrome-headless-shell");
    let version_dir = cache_root.join(platform_key).join("157.0.8103.78");
    fs::create_dir_all(version_dir.join(binary_name).parent().unwrap()).unwrap();

    // Empty cache is not ready.
    assert!(cached(&cache_root).explicit_or_cached_browser().is_none());

    // Symlinked binary must be rejected.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let outside = dir.path().join("outside-chrome");
        fs::write(&outside, "#!/bin/sh\nexit 0\n").expect("write outside");
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o755)).expect("chmod");
        std::os::unix::fs::symlink(&outside, version_dir.join(binary_name)).expect("symlink");
        assert!(
            cached(&cache_root).explicit_or_cached_browser().is_none(),
            "symlinked chrome-headless-shell must be rejected"
        );
        fs::remove_file(version_dir.join(binary_name)).expect("remove symlink");
    }

    // Regular executable binary is detected.
    let bin = version_dir.join(binary_name);
    fs::write(&bin, "#!/bin/sh\nexit 0\n").expect("write binary");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o644)).expect("chmod 644");
        assert!(
            cached(&cache_root).explicit_or_cached_browser().is_none(),
            "non-executable binary must be rejected"
        );
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).expect("chmod 755");
    }
    assert!(cached(&cache_root).explicit_or_cached_browser().is_some());

    // The direct backend resolves the cached shell before any system or Playwright browser.
    let config = cached(&cache_root);
    assert_eq!(config.browser().as_deref(), Some(bin.as_path()));
}
