//! The one-time headless browser install on first use (lazy_install.rs): installs once when nothing is there,
//! never when a browser is, shares one install between concurrent opens, and refuses honestly when it fails.

use super::tests::{FULL_MOCK_SCRIPT, make_config, open_req, write_mock_script};
use super::*;
use std::sync::atomic::AtomicUsize;
use tempfile::TempDir;

/// The mock helper, answering open with the cache root the host passed it.
fn shell_dir_reporting_script() -> String {
    FULL_MOCK_SCRIPT.replace(
        "url: p.request.url,",
        "url: p.request.url, shellDir: process.env.GOAT2_CHROME_HEADLESS_SHELL_DIR || null,",
    )
}

/// Writes a cached shell the way the host installer publishes one.
fn place_shell(cache_root: &Path) -> PathBuf {
    let platform = goat2_host_kit::chromium::current_shell_platform().expect("supported platform");
    let bin = goat2_host_kit::chromium::pinned_shell(cache_root, platform);
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::write(&bin, b"#!/bin/sh\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    bin
}

struct Setup {
    _dir: TempDir,
    cache_root: PathBuf,
    marker: PathBuf,
    client: Arc<BrowserHelperClient>,
    installs: Arc<AtomicUsize>,
}

/// A client with no explicit browser, system browsers hidden, the cache at `<tmp>/cache` and a fake installer
/// that counts its calls, waits `delay`, then runs `outcome` against the cache root.
fn setup(delay: Duration, outcome: fn(&Path) -> Result<PathBuf, String>) -> Setup {
    let dir = TempDir::new().unwrap();
    let script = write_mock_script(&dir, "mock.js", &shell_dir_reporting_script());
    let marker = dir.path().join("helper-spawned");
    let cache_root = dir.path().join("cache");
    let mut cfg = make_config(script, None);
    cfg.args.push(marker.clone().into_os_string());
    cfg.chrome_headless_shell_dir = Some(cache_root.clone());
    let client = Arc::new(BrowserHelperClient::new(cfg));
    client.hide_system_browsers_for_test();
    let installs = Arc::new(AtomicUsize::new(0));
    let (count, root) = (installs.clone(), cache_root.clone());
    client.set_browser_installer(Arc::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
        let root = root.clone();
        Box::pin(async move {
            // discipline-allow: test-fixed-sleep simulated download time of a fake installer; no child or file is read after it
            tokio::time::sleep(delay).await;
            outcome(&root)
        })
    }));
    Setup {
        _dir: dir,
        cache_root,
        marker,
        client,
        installs,
    }
}

fn thread() -> ScreenRelayThreadKey {
    ScreenRelayThreadKey::new("env:thread-lazy").unwrap()
}

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(20)
}

fn opened_shell_dir(sent: &TabSend) -> Option<String> {
    match sent {
        TabSend::Answered(ScreenTabOutcome::Ok { value, .. }) => value
            .as_ref()
            .and_then(|v| v.as_value().get("shellDir"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        _ => None,
    }
}

#[tokio::test]
async fn first_open_without_a_browser_installs_once_then_launches_with_the_cache() {
    let s = setup(Duration::from_millis(50), |root| Ok(place_shell(root)));
    assert_eq!(
        s.client.readiness(),
        BrowserHelperReadiness::BrowserNotInstalled
    );
    let sent = s
        .client
        .send(&thread(), open_req("https://example.com/"), deadline())
        .await;
    assert_eq!(s.installs.load(Ordering::SeqCst), 1);
    assert_eq!(
        opened_shell_dir(&sent).as_deref(),
        s.cache_root.to_str(),
        "the helper started after the install, pointed at the cache: {sent:?}"
    );
    assert_eq!(s.client.browser_install_note(), None);
    assert_eq!(s.client.readiness(), BrowserHelperReadiness::Ready);
    s.client
        .send(&thread(), open_req("https://example.com/2"), deadline())
        .await;
    assert_eq!(
        s.installs.load(Ordering::SeqCst),
        1,
        "never installed twice"
    );
    s.client.shutdown().await;
}

#[tokio::test]
async fn a_cached_or_explicit_browser_never_installs() {
    let s = setup(Duration::ZERO, |root| Ok(place_shell(root)));
    place_shell(&s.cache_root);
    let sent = s
        .client
        .send(&thread(), open_req("https://example.com/"), deadline())
        .await;
    assert!(opened_shell_dir(&sent).is_some(), "{sent:?}");
    assert_eq!(s.installs.load(Ordering::SeqCst), 0);
    s.client.shutdown().await;

    // An explicit GOAT2_BROWSER_HELPER_EXECUTABLE, even a missing one, is never replaced by a download: the
    // helper answers for itself.
    let dir = TempDir::new().unwrap();
    let script = write_mock_script(&dir, "mock.js", FULL_MOCK_SCRIPT);
    let client = BrowserHelperClient::new(make_config(script, Some(dir.path().join("missing"))));
    client.hide_system_browsers_for_test();
    let installs = Arc::new(AtomicUsize::new(0));
    let count = installs.clone();
    client.set_browser_installer(Arc::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Err("must not run".to_owned()) })
    }));
    client
        .send(&thread(), open_req("https://example.com/"), deadline())
        .await;
    assert_eq!(installs.load(Ordering::SeqCst), 0);
    client.shutdown().await;
}

#[tokio::test]
async fn concurrent_opens_share_one_install() {
    let s = setup(Duration::from_millis(300), |root| Ok(place_shell(root)));
    let sends = (0..4).map(|i| {
        let client = s.client.clone();
        async move {
            client
                .send(
                    &thread(),
                    open_req(&format!("https://example.com/{i}")),
                    deadline(),
                )
                .await
        }
    });
    for sent in futures_util::future::join_all(sends).await {
        assert!(opened_shell_dir(&sent).is_some(), "{sent:?}");
    }
    assert_eq!(s.installs.load(Ordering::SeqCst), 1);
    s.client.shutdown().await;
}

#[tokio::test]
async fn a_failed_install_refuses_with_its_reason_and_is_not_retried_at_once() {
    let s = setup(Duration::ZERO, |_| {
        Err("GOAT could not install its headless browser: Browser download failed: offline.".into())
    });
    let sent = s
        .client
        .send(&thread(), open_req("https://example.com/"), deadline())
        .await;
    assert!(matches!(sent, TabSend::Unavailable), "{sent:?}");
    assert_eq!(
        s.client.browser_install_note(),
        Some(crate::screen::relay::BrowserInstallNote::Failed(
            "GOAT could not install its headless browser: Browser download failed: offline.".into()
        ))
    );
    assert!(!s.marker.exists(), "no helper started without a browser");
    let again = s
        .client
        .send(&thread(), open_req("https://example.com/"), deadline())
        .await;
    assert!(matches!(again, TabSend::Unavailable));
    assert_eq!(
        s.installs.load(Ordering::SeqCst),
        1,
        "backed off, no second download"
    );
}

#[tokio::test]
async fn an_install_longer_than_the_call_keeps_running_and_says_so() {
    let s = setup(Duration::from_secs(3), |root| Ok(place_shell(root)));
    // Five seconds stay for the launch, so this call waits about one second for the install.
    let short = Instant::now() + LAUNCH_RESERVE + Duration::from_secs(1);
    let sent = s
        .client
        .send(&thread(), open_req("https://example.com/"), short)
        .await;
    assert!(matches!(sent, TabSend::Unavailable), "{sent:?}");
    assert_eq!(
        s.client.browser_install_note(),
        Some(crate::screen::relay::BrowserInstallNote::Installing)
    );
    let sent = s
        .client
        .send(&thread(), open_req("https://example.com/"), deadline())
        .await;
    assert!(opened_shell_dir(&sent).is_some(), "{sent:?}");
    assert_eq!(
        s.installs.load(Ordering::SeqCst),
        1,
        "the second call joined it"
    );
    s.client.shutdown().await;
}

#[tokio::test]
async fn without_an_installer_nothing_is_downloaded() {
    // What a host with GOAT2_BROWSER_AUTO_INSTALL=0 sees through the installer is covered in
    // goat2-host-assets (ensure_refuses_without_a_download_when_auto_install_is_off); a client with no
    // installer keeps the helper's own answer.
    let dir = TempDir::new().unwrap();
    let script = write_mock_script(&dir, "mock.js", FULL_MOCK_SCRIPT);
    let mut cfg = make_config(script, None);
    cfg.chrome_headless_shell_dir = Some(dir.path().join("cache"));
    let client = BrowserHelperClient::new(cfg);
    client.hide_system_browsers_for_test();
    assert!(matches!(
        client.inner.ensure_browser(deadline()).await,
        EnsureBrowser::Unmanaged
    ));
    assert_eq!(client.browser_install_note(), None);
    assert!(!dir.path().join("cache").exists());
}
