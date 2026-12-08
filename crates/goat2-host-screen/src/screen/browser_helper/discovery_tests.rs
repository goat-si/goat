//! Configuration discovery, browser probe, Debug redaction and environment allowlist tests.

use super::config::helper_args;
use super::tests::*;
use super::*;
use std::fs;
use tempfile::TempDir;

#[test]
fn helper_files_present_checks_the_entry_after_the_heap_flag() {
    let dir = TempDir::new().unwrap();
    let entry = dir.path().join("main.js");
    fs::write(&entry, "// helper").unwrap();
    let mut cfg = make_config(entry.clone(), None);
    cfg.args = helper_args(entry.clone().into_os_string());
    assert!(cfg.helper_files_present());
    fs::remove_file(&entry).unwrap();
    assert!(!cfg.helper_files_present(), "a missing entry is not ready");
}

/// Windows starts the helper as node.exe itself: a PATH with only a node.cmd shim (which std would
/// run through cmd.exe) has no usable Node, a bare `node` override means node.exe, and an explicit
/// .cmd override is refused.
#[cfg(windows)]
#[test]
fn windows_node_lookup_takes_node_exe_and_never_a_cmd_shim() {
    let dir = TempDir::new().unwrap();
    let shim = dir.path().join("node.cmd");
    fs::write(&shim, "@echo off").unwrap();
    let path = Some(dir.path().as_os_str());
    assert_eq!(resolve_node_in_path(path), None);
    assert_eq!(resolve_node_program(Some(OsStr::new("node")), path), None);
    assert_eq!(resolve_node_program(Some(shim.as_os_str()), path), None);
    let exe = dir.path().join("node.exe");
    fs::write(&exe, "MZ").unwrap();
    assert_eq!(resolve_node_in_path(path), Some(exe.clone()));
    assert_eq!(
        resolve_node_program(Some(OsStr::new("node")), path),
        Some(exe)
    );
}

#[test]
fn a_headless_install_runs_the_browser_helper_on_the_node_beside_the_host() {
    let dir = TempDir::new().unwrap();
    let exe = dir.path().join("goat2-host");
    fs::write(&exe, "host").unwrap();
    let entry = dir
        .path()
        .join("browser-helper")
        .join("dist")
        .join("main.js");
    fs::create_dir_all(entry.parent().unwrap()).unwrap();
    fs::write(&entry, "// helper").unwrap();
    let no_path = Some(OsString::new());
    assert!(
        BrowserHelperConfig::discover_with(
            None,
            None,
            None,
            None,
            None,
            no_path.clone(),
            Some(&exe)
        )
        .is_none(),
        "no Node beside the host and none on PATH"
    );
    let node = if cfg!(windows) {
        dir.path().join("node").join("node.exe")
    } else {
        dir.path().join("node").join("bin").join("node")
    };
    fs::create_dir_all(node.parent().unwrap()).unwrap();
    fs::write(&node, "node").unwrap();
    let cfg = BrowserHelperConfig::discover_with(None, None, None, None, None, no_path, Some(&exe))
        .expect("browser helper on the bundled Node");
    assert_eq!(cfg.program, node);
    // PERF-P1-04: the heap ceiling goes before the entry.
    assert_eq!(
        cfg.args,
        vec![
            OsString::from("--max-old-space-size=512"),
            entry.into_os_string()
        ]
    );
    assert!(!cfg.run_as_node);
}

#[test]
fn config_discovery_respects_disable_explicit_entry_and_priority() {
    let dir = TempDir::new().unwrap();
    let fake_node = dir.path().join("fake-node");
    fs::write(&fake_node, "#!/bin/sh\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&fake_node).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&fake_node, perms).unwrap();
    }
    let repo_root = dir.path().join("repo");
    let dist_entry = repo_root
        .join("apps")
        .join("browser-helper")
        .join("dist")
        .join("main.js");
    let src_entry = repo_root
        .join("apps")
        .join("browser-helper")
        .join("src")
        .join("main.ts");
    fs::create_dir_all(dist_entry.parent().unwrap()).unwrap();
    fs::create_dir_all(src_entry.parent().unwrap()).unwrap();
    fs::write(&src_entry, "// src").unwrap();

    let fake_exe = repo_root.join("target").join("debug").join("goat2-host");
    fs::create_dir_all(fake_exe.parent().unwrap()).unwrap();

    // Finds src/main.ts when dist/main.js does not exist yet.
    let cfg = BrowserHelperConfig::discover_with(
        None,
        None,
        Some(fake_node.clone().into_os_string()),
        None,
        None,
        None,
        Some(&fake_exe),
    )
    .expect("should discover src/main.ts");
    assert_eq!(cfg.args, helper_args(src_entry.clone().into_os_string()));

    // Prefers dist/main.js over src/main.ts when both exist.
    fs::write(&dist_entry, "// dist").unwrap();
    let cfg_dist = BrowserHelperConfig::discover_with(
        None,
        None,
        Some(fake_node.clone().into_os_string()),
        Some(OsString::from("1")),
        None,
        None,
        Some(&fake_exe),
    )
    .expect("should prefer dist/main.js");
    assert_eq!(cfg_dist.args, helper_args(dist_entry.into_os_string()));
    assert!(cfg_dist.run_as_node);

    // GOAT2_BROWSER_HELPER=0 disables discovery.
    assert!(
        BrowserHelperConfig::discover_with(
            Some(OsString::from("0")),
            None,
            Some(fake_node.clone().into_os_string()),
            None,
            None,
            None,
            Some(&fake_exe),
        )
        .is_none()
    );

    // Explicit GOAT2_BROWSER_HELPER_ENTRY set to nonexistent path does NOT silently fall back.
    assert!(
        BrowserHelperConfig::discover_with(
            None,
            Some(dir.path().join("does-not-exist.js").into_os_string()),
            Some(fake_node.into_os_string()),
            None,
            None,
            None,
            Some(&fake_exe),
        )
        .is_none()
    );
}

#[test]
fn discover_never_executes_helper_from_untrusted_cwd() {
    let dir = TempDir::new().unwrap();
    let fake_node = dir.path().join("fake-node");
    fs::write(&fake_node, "#!/bin/sh\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&fake_node).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&fake_node, perms).unwrap();
    }

    // Untrusted directory containing helper files unrelated to current_exe.
    let untrusted_cwd = dir.path().join("untrusted-cwd");
    let untrusted_src = untrusted_cwd
        .join("apps")
        .join("browser-helper")
        .join("src")
        .join("main.ts");
    let untrusted_dist = untrusted_cwd
        .join("apps")
        .join("browser-helper")
        .join("dist")
        .join("main.js");
    fs::create_dir_all(untrusted_src.parent().unwrap()).unwrap();
    fs::create_dir_all(untrusted_dist.parent().unwrap()).unwrap();
    fs::write(&untrusted_src, "// untrusted src").unwrap();
    fs::write(&untrusted_dist, "// untrusted dist").unwrap();

    // Executable in an unrelated directory must NEVER discover untrusted_cwd's helper.
    let fake_exe = dir.path().join("install").join("bin").join("goat2-host");
    fs::create_dir_all(fake_exe.parent().unwrap()).unwrap();
    assert!(find_candidate_entry(Some(&fake_exe)).is_none());
    assert!(find_candidate_entry(None).is_none());
    assert!(
        BrowserHelperConfig::discover_with(
            None,
            None,
            Some(fake_node.clone().into_os_string()),
            None,
            None,
            None,
            Some(&fake_exe),
        )
        .is_none()
    );

    // Packaged helper relative to current_exe IS discovered.
    let packaged_entry = fake_exe
        .parent()
        .unwrap()
        .join("browser-helper")
        .join("dist")
        .join("main.js");
    fs::create_dir_all(packaged_entry.parent().unwrap()).unwrap();
    fs::write(&packaged_entry, "// packaged dist").unwrap();
    let cfg = BrowserHelperConfig::discover_with(
        None,
        None,
        Some(fake_node.into_os_string()),
        None,
        None,
        None,
        Some(&fake_exe),
    )
    .expect("should discover packaged entry next to current_exe");
    assert_eq!(cfg.args, helper_args(packaged_entry.into_os_string()));
}

#[test]
fn packaged_macos_dev_and_nightly_bundles_discover_helper_and_electron_runtime() {
    for app_name in ["GOAT 2 (Dev)", "GOAT 2 (Nightly)"] {
        let dir = TempDir::new().unwrap();
        let contents = dir.path().join(format!("{app_name}.app")).join("Contents");
        let host_exe = contents.join("Resources").join("bin").join("goat2-host");
        let helper_entry = contents
            .join("Resources")
            .join("browser-helper")
            .join("dist")
            .join("main.js");
        let electron_bin = contents.join("MacOS").join(app_name);
        let info_plist = contents.join("Info.plist");

        fs::create_dir_all(host_exe.parent().unwrap()).unwrap();
        fs::create_dir_all(helper_entry.parent().unwrap()).unwrap();
        fs::create_dir_all(electron_bin.parent().unwrap()).unwrap();
        fs::write(&host_exe, "#!/bin/sh\n").unwrap();
        fs::write(&helper_entry, "// bundled browser helper").unwrap();
        fs::write(&electron_bin, "#!/bin/sh\n").unwrap();
        fs::write(
            &info_plist,
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>CFBundleExecutable</key><string>{app_name}</string></dict></plist>\n"
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&electron_bin).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&electron_bin, perms).unwrap();
        }

        // Even with an empty PATH (no system `node`), packaged discovery resolves
        // Contents/Resources/browser-helper/dist/main.js (NOT Resources/Resources/...)
        // and runs it with the app's own Electron binary (run_as_node = true).
        let cfg = BrowserHelperConfig::discover_with(
            None,
            None,
            None,
            None,
            None,
            Some(OsString::from("")),
            Some(&host_exe),
        )
        .unwrap_or_else(|| panic!("expected packaged discovery for {app_name}"));
        // The heap ceiling, then the entry (the app's Electron as Node reads V8 flags from its arguments).
        assert_eq!(cfg.args.len(), 2);
        assert_eq!(cfg.args[0], OsString::from("--max-old-space-size=512"));
        assert_eq!(
            fs::canonicalize(&cfg.args[1]).unwrap(),
            fs::canonicalize(&helper_entry).unwrap()
        );
        assert_eq!(
            fs::canonicalize(&cfg.program).unwrap(),
            fs::canonicalize(&electron_bin).unwrap()
        );
        assert!(cfg.run_as_node);

        // When GOAT2_BROWSER_HELPER_RUN_AS_NODE=0, packaged Electron is skipped and PATH node is used.
        let fake_path_dir = dir.path().join("path-bin");
        let path_node = fake_path_dir.join(format!("node{}", std::env::consts::EXE_SUFFIX));
        fs::create_dir_all(&fake_path_dir).unwrap();
        fs::write(&path_node, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&path_node).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&path_node, perms).unwrap();
        }
        let cfg_no_run_as_node = BrowserHelperConfig::discover_with(
            None,
            None,
            None,
            Some(OsString::from("0")),
            None,
            Some(fake_path_dir.into_os_string()),
            Some(&host_exe),
        )
        .expect("should fall back to PATH node when run_as_node=0");
        assert_eq!(cfg_no_run_as_node.program, path_node);
        assert!(!cfg_no_run_as_node.run_as_node);
    }
}

#[tokio::test]
async fn binary_probe_cache_refreshes_after_ttl_when_browser_installed() {
    let dir = TempDir::new().unwrap();
    let script = write_mock_script(&dir, "probe_ttl.js", FULL_MOCK_SCRIPT);
    let browser_path = dir.path().join("late-chromium");
    let client = BrowserHelperClient::new(make_config(script, Some(browser_path.clone())));

    // Initially missing -> BrowserNotInstalled, cached for default 5s TTL.
    assert_eq!(
        client.readiness(),
        BrowserHelperReadiness::BrowserNotInstalled
    );
    // Creating the binary on disk is not observed until the TTL expires (proves cache hit).
    fs::write(&browser_path, "installed-chromium").unwrap();
    assert_eq!(
        client.readiness(),
        BrowserHelperReadiness::BrowserNotInstalled
    );

    // Shorten TTL so the cached disk probe expires and picks up the newly installed browser.
    client.set_binary_probe_ttl(Duration::from_millis(15));
    let deadline = Instant::now() + Duration::from_secs(2);
    while client.readiness() != BrowserHelperReadiness::Ready && Instant::now() < deadline {
        // discipline-allow: test-fixed-sleep bounded poll (2 s max) until the condition holds (moved unchanged from browser_helper.rs)
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(client.readiness(), BrowserHelperReadiness::Ready);

    // Even an authoritative BrowserNotInstalled re-checks after the TTL expires.
    client.set_binary_probe_ttl(Duration::from_secs(30));
    client.inner.record_verified_browser(false);
    assert_eq!(
        client.readiness(),
        BrowserHelperReadiness::BrowserNotInstalled
    );
    client.set_binary_probe_ttl(Duration::from_millis(15));
    let deadline2 = Instant::now() + Duration::from_secs(2);
    while client.readiness() != BrowserHelperReadiness::Ready && Instant::now() < deadline2 {
        // discipline-allow: test-fixed-sleep bounded poll (2 s max) until the condition holds (moved unchanged from browser_helper.rs)
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(client.readiness(), BrowserHelperReadiness::Ready);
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
    let dir = TempDir::new().unwrap();
    let script = write_mock_script(&dir, "dbg.js", FULL_MOCK_SCRIPT);
    let client = Arc::new(BrowserHelperClient::new(make_config(script, None)));
    let port = FallbackTabPort::new(relay, Some(client.clone()));
    assert!(!format!("{client:?}").contains(&cred));
    assert!(!format!("{port:?}").contains(&cred));
}

#[test]
fn allowed_env_vars_include_required_windows_keys() {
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
        assert!(
            ALLOWED_ENV_VARS.contains(&key),
            "missing Windows env key {key} in ALLOWED_ENV_VARS"
        );
    }
}

#[test]
fn verified_chrome_headless_shell_cache_is_detected_and_wired_to_child() {
    let Some(platform) = goat2_host_kit::chromium::current_shell_platform() else {
        return;
    };
    let (platform_key, binary_name) = (platform.key, platform.binary);
    let dir = TempDir::new().expect("tempdir");
    let cache_root = dir.path().join("tools").join("chrome-headless-shell");
    let version_dir = cache_root.join(platform_key).join("157.0.8103.78");
    fs::create_dir_all(&version_dir).expect("create cache version dir");

    // Empty cache is not ready.
    assert!(!has_verified_chrome_headless_shell_in_dir(&cache_root));

    // Symlinked binary must be rejected.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let outside = dir.path().join("outside-chrome");
        fs::write(&outside, "#!/bin/sh\nexit 0\n").expect("write outside");
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o755)).expect("chmod");
        std::os::unix::fs::symlink(&outside, version_dir.join(binary_name)).expect("symlink");
        assert!(
            !has_verified_chrome_headless_shell_in_dir(&cache_root),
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
            !has_verified_chrome_headless_shell_in_dir(&cache_root),
            "non-executable binary must be rejected"
        );
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).expect("chmod 755");
    }
    assert!(has_verified_chrome_headless_shell_in_dir(&cache_root));

    // Client forwards GOAT2_CHROME_HEADLESS_SHELL_DIR env and chromeHeadlessShellDir init param.
    let mut cfg = make_config(dir.path().join("helper.js"), None);
    cfg.chrome_headless_shell_dir = Some(cache_root.clone());
    let client = BrowserHelperClient::new(cfg);
    let cmd = client.inner.build_std_command_with_env(|_| None);
    let has_env = cmd.get_envs().any(|(k, v)| {
        k == OsStr::new(ENV_CHROME_HEADLESS_SHELL_DIR) && v == Some(cache_root.as_os_str())
    });
    assert!(
        has_env,
        "expected GOAT2_CHROME_HEADLESS_SHELL_DIR on child command"
    );
    let init = client.inner.init_params();
    assert_eq!(
        init.get("chromeHeadlessShellDir").and_then(Value::as_str),
        cache_root.to_str()
    );
}
