//! Browser discovery and pinned Chrome for Testing installation for HTML preview.
//!
//! Paths, overrides and the system candidate list come from `goat2_host_kit::chromium`, which the
//! Rust DirectCDP backend reads too, so both use one browser cache.
//!
//! The download is untrusted until both its length and digest match the pinned release. Extract
//! into a private staging directory, reject escaping paths and links, then publish by rename. One host at a time
//! installs into a cache root (`.install-lock`).

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::io::AsyncWriteExt;

use goat2_host_kit::chromium::{self, BrowserLock};
use sha2::{Digest, Sha256};

const VERSION: &str = chromium::PINNED_VERSION;
const INSTALLING: &str = "GOAT is installing its headless browser. Try again in a minute.";
const MANAGED_OFF: &str = "GOAT's own browser is turned off (GOAT2_MANAGED_CHROME=0). Install Google Chrome or Chromium, or remove that setting.";
const AUTO_INSTALL_OFF: &str = "GOAT's headless browser is not installed and its automatic download is turned off (GOAT2_BROWSER_AUTO_INSTALL=0).";
/// The most a browser may take, both as an archive and unpacked.
const MAX_BYTES: u64 = 500 * 1024 * 1024;
const INSTALL_LOCK: &str = ".install-lock";
const STAGING: &str = ".download-";
/// Longer than another host's whole download may take.
const LOCK_WAIT: Duration = Duration::from_secs(20 * 60);

/// What GOAT may do about a browser of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Managed {
    Off,
    CachedOnly,
    Install,
}

impl Managed {
    fn from_env() -> Self {
        Self::from_values(|key| std::env::var_os(key))
    }

    fn from_values(value: impl Fn(&str) -> Option<std::ffi::OsString>) -> Self {
        let is_on = |key| chromium::switch_is_on(value(key).as_deref());
        match (
            is_on(chromium::ENV_MANAGED_CHROME),
            is_on(chromium::ENV_AUTO_INSTALL),
        ) {
            (false, _) => Self::Off,
            (true, false) => Self::CachedOnly,
            (true, true) => Self::Install,
        }
    }
}

#[derive(Clone, Copy)]
struct Release {
    platform: chromium::ShellPlatform,
    bytes: u64,
    sha256: &'static str,
}

fn release(os: &str, arch: &str) -> Option<Release> {
    let shell = chromium::shell_platform(os, arch)?;
    let (bytes, sha256) = match shell.key {
        "chrome-linux64" => (
            203_266_906,
            "9223832977a13db3646201b1341c1f9cf08afa3ceae92540116d7b0c062364fb",
        ),
        "chrome-linux-arm64" => (
            203_144_198,
            "f354d666822a11d8fe99e923c44be77dd226fab2750c5b5947e6318818bf10f1",
        ),
        "chrome-mac-arm64" => (
            196_634_479,
            "bf3b49d0fe62a62397e98641aa736ef813c46014f03ec13d4913442e6966c7fc",
        ),
        "chrome-mac-x64" => (
            207_246_731,
            "8f9590a4e011ba4ea135f50c711f8bf2c7f32b1fac20de68d1b85f010f095ab3",
        ),
        "chrome-win32" => (
            190_974_375,
            "313261468c4b205198778b112c9ac6e44dff0ff501085b0f9336d7feae2b3715",
        ),
        "chrome-win64" => (
            209_854_321,
            "5f6ec40206407112702e163bf694d07f9fdc8ccbd346c70ce61fa62f716493f9",
        ),
        _ => return None,
    };
    Some(Release {
        platform: shell,
        bytes,
        sha256,
    })
}

impl Release {
    fn url(self) -> String {
        let archive = self.platform.key;
        let platform = archive.trim_start_matches("chrome-");
        format!(
            "https://storage.googleapis.com/chrome-for-testing-public/{VERSION}/{platform}/{archive}.zip"
        )
    }
    /// `<cache root>/<platform>/<VERSION>/<binary>`.
    fn executable(self, cache_root: &Path) -> PathBuf {
        chromium::pinned_shell(cache_root, self.platform)
    }
}

fn runnable(path: &Path) -> bool {
    chromium::is_runnable(path)
}

/// The installed pinned browser in the first cache root that has one. Only the pinned version counts, so
/// a pin bump still brings a fresh browser for untrusted HTML.
fn cached_executable(roots: &[PathBuf], release: Release) -> Option<PathBuf> {
    roots
        .iter()
        .filter_map(|root| chromium::pinned_cached_shell(root, release.platform))
        .find(|path| chromium::is_trusted(path))
}

type InstallResult = Result<PathBuf, String>;

#[derive(Clone)]
enum State {
    /// The one install running for this cache root; its result is published on the channel.
    Installing(tokio::sync::watch::Receiver<Option<InstallResult>>),
    Done(PathBuf),
    Failed(String),
}
static INSTALLS: OnceLock<Mutex<HashMap<PathBuf, State>>> = OnceLock::new();

fn installs() -> Result<std::sync::MutexGuard<'static, HashMap<PathBuf, State>>, String> {
    INSTALLS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .map_err(|_| "Browser installer state is unavailable.".to_string())
}

/// Starts the one background install into `cache_root` (the caller holds the state lock and saw no install
/// running). The task runs to its end even when every waiter gives up, so a slow download is never cut short.
fn start_install(
    states: &mut HashMap<PathBuf, State>,
    cache_root: PathBuf,
    release: Release,
    url: String,
) -> tokio::sync::watch::Receiver<Option<InstallResult>> {
    let (done, receiver) = tokio::sync::watch::channel(None);
    states.insert(cache_root.clone(), State::Installing(receiver.clone()));
    tokio::spawn(async move {
        let result = install(&cache_root, release, &url)
            .await
            .map_err(|e| format!("GOAT could not install its headless browser: {e}"));
        if let Ok(mut states) = installs() {
            states.insert(
                cache_root,
                match &result {
                    Ok(path) => State::Done(path.clone()),
                    Err(error) => State::Failed(error.clone()),
                },
            );
        }
        let _ = done.send(Some(result));
    });
    receiver
}

/// The pinned release for this build and the cache roots, in lookup order (the first is where an install goes).
fn pinned_release_and_roots(data_dir: &Path) -> Result<(Release, Vec<PathBuf>), String> {
    let release = release(std::env::consts::OS, std::env::consts::ARCH).ok_or_else(|| {
        format!(
            "GOAT's headless browser is not available on {}-{}.",
            std::env::consts::OS,
            std::env::consts::ARCH
        )
    })?;
    let roots = chromium::cache_roots(
        data_dir,
        std::env::var_os(chromium::ENV_CACHE_DIR).as_deref(),
    );
    Ok((release, roots))
}

fn install_root(roots: Vec<PathBuf>, release: Release) -> Result<PathBuf, String> {
    let had_one = !roots.is_empty();
    // Agents behind the Vault fence could change a browser there.
    let is_open =
        |root: &PathBuf| goat2_engine_api::vault_fence::agent_writable(&release.executable(root));
    let Some(cache_root) = roots.into_iter().find(|root| !is_open(root)) else {
        if had_one {
            return Err(FENCED_FOLDER.to_owned());
        }
        return Err("GOAT has no folder for its headless browser.".to_owned());
    };
    if !cache_root.is_absolute() {
        return Err("GOAT could not resolve its headless browser folder.".to_owned());
    }
    Ok(cache_root)
}

/// Installs the pinned Chrome for Testing into the first cache root once and waits for it: the headless
/// Rust DirectCDP backend calls this on first use when it found no explicit, system or cached browser. A cached pinned
/// browser is returned without any download; concurrent callers (and a running html.preview install) share one
/// download. Refuses without touching the network when `GOAT2_BROWSER_AUTO_INSTALL=0` or `GOAT2_MANAGED_CHROME=0`.
pub async fn ensure_headless_shell(data_dir: &Path) -> Result<PathBuf, String> {
    let (release, roots) = pinned_release_and_roots(data_dir)?;
    // Only the first root counts: it is the one root the helper is told about (GOAT2_CHROME_HEADLESS_SHELL_DIR), so a
    // shell in the data directory's root behind an override would be invisible to it.
    let roots = helper_roots(roots);
    ensure_in(roots, release, release.url(), Managed::from_env()).await
}

fn helper_roots(mut roots: Vec<PathBuf>) -> Vec<PathBuf> {
    roots.truncate(1);
    roots
}

/// Installs the headless browser for the DirectCDP backend; the shape of goat2-host-screen's `BrowserInstallFn`.
pub type HelperInstaller = std::sync::Arc<
    dyn Fn() -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<PathBuf, String>> + Send>>
        + Send
        + Sync,
>;

/// [ensure_headless_shell] for `data_dir`, as the DirectCDP backend's first-use installer.
pub fn helper_installer(data_dir: PathBuf) -> HelperInstaller {
    std::sync::Arc::new(move || {
        let data_dir = data_dir.clone();
        Box::pin(async move { ensure_headless_shell(&data_dir).await })
    })
}

async fn ensure_in(
    roots: Vec<PathBuf>,
    release: Release,
    url: String,
    managed: Managed,
) -> Result<PathBuf, String> {
    if managed == Managed::Off {
        return Err(MANAGED_OFF.to_owned());
    }
    if let Some(path) = cached_executable(&roots, release) {
        return Ok(path);
    }
    if managed == Managed::CachedOnly {
        return Err(AUTO_INSTALL_OFF.to_owned());
    }
    let cache_root = install_root(roots, release)?;
    let mut receiver = {
        let mut states = installs()?;
        match states.get(&cache_root) {
            Some(State::Installing(receiver)) => receiver.clone(),
            Some(State::Done(path)) if chromium::is_trusted(path) => return Ok(path.clone()),
            _ => start_install(&mut states, cache_root, release, url),
        }
    };
    let result = receiver
        .wait_for(Option::is_some)
        .await
        .map_err(|_| "The browser install stopped before it finished.".to_owned())?
        .clone();
    result.unwrap_or_else(|| Err("The browser install stopped before it finished.".to_owned()))
}

const FENCED_FOLDER: &str = "Agents can change the folder that GOAT2_CHROME_HEADLESS_SHELL_DIR names, so GOAT keeps no browser there while the Vault fence is on. Remove the variable to use GOAT's own folder.";
const FENCED_BROWSER: &str = "Agents can change the browser that GOAT2_BROWSER_HELPER_EXECUTABLE names, so GOAT does not use it while the Vault fence is on.";

/// Uses `GOAT2_BROWSER_HELPER_EXECUTABLE` when set (a missing path is an error, as in the DirectCDP
/// backend), else a system browser, else the pinned browser in the `GOAT2_CHROME_HEADLESS_SHELL_DIR` root
/// or the data directory's root. Otherwise starts one background install per cache root (into the
/// first root, the one DirectCDP uses; shared with [ensure_headless_shell]) and
/// immediately returns a retryable message; failures remain visible. `GOAT2_BROWSER_AUTO_INSTALL=0`
/// refuses instead of downloading, and `GOAT2_MANAGED_CHROME=0` stops after the system browser.
pub async fn executable(data_dir: &Path) -> Result<PathBuf, String> {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(path) = std::env::var_os("GOAT2_TEST_CHROME").map(PathBuf::from) {
        return runnable(&path)
            .then_some(path)
            .ok_or_else(|| "GOAT2_TEST_CHROME is not executable.".to_owned());
    }
    if let Some(configured) =
        std::env::var_os(chromium::ENV_EXECUTABLE).filter(|value| !value.is_empty())
    {
        let path = PathBuf::from(configured);
        return if chromium::is_trusted(&path) {
            Ok(path)
        } else if runnable(&path) {
            Err(FENCED_BROWSER.to_owned())
        } else {
            Err(format!(
                "{} does not point at an executable browser ({}).",
                chromium::ENV_EXECUTABLE,
                path.display()
            ))
        };
    }
    if let Some(path) = chromium::system_browser() {
        return Ok(path);
    }
    managed_executable(data_dir, Managed::from_env())
}

/// The part of [executable] that is about GOAT's own browser.
fn managed_executable(data_dir: &Path, managed: Managed) -> Result<PathBuf, String> {
    if managed == Managed::Off {
        return Err(MANAGED_OFF.to_owned());
    }
    let (release, roots) = pinned_release_and_roots(data_dir)?;
    if let Some(path) = cached_executable(&roots, release) {
        return Ok(path);
    }
    if managed == Managed::CachedOnly {
        return Err(AUTO_INSTALL_OFF.to_owned());
    }
    let cache_root = install_root(roots, release)?;
    let mut states = installs()?;
    match states.get(&cache_root) {
        Some(State::Installing(_)) => return Err(INSTALLING.to_string()),
        Some(State::Done(path)) if chromium::is_trusted(path) => return Ok(path.clone()),
        Some(State::Failed(error)) => {
            let error = error.clone();
            states.remove(&cache_root);
            return Err(error);
        }
        _ => {}
    }
    let url = release.url();
    drop(start_install(&mut states, cache_root, release, url));
    Err(INSTALLING.to_string())
}

/// The folder of a running install, with the lock that keeps other installs out until the folder is gone.
struct Staging {
    path: PathBuf,
    lock: Option<BrowserLock>,
}

impl Staging {
    /// Not on an async worker (#7116).
    fn remove(mut self) {
        if let Some(lock) = self.lock.take() {
            remove_staging(&self.path, lock);
        }
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let path = std::mem::take(&mut self.path);
        if let (Some(lock), Ok(runtime)) = (self.lock.take(), tokio::runtime::Handle::try_current())
        {
            runtime.spawn_blocking(move || remove_staging(&path, lock));
        }
    }
}

fn remove_staging(path: &Path, _lock: BrowserLock) {
    if std::fs::remove_dir_all(path).is_err() {
        // The next install removes what is left (remove_stale_dirs).
        tracing::warn!("browser install: could not remove its staging folder");
    }
}

static ACTIVE_PROFILES: std::sync::Mutex<Option<std::collections::HashSet<PathBuf>>> =
    std::sync::Mutex::new(None);

/// A pool profile is registered under the same lock used by stale cleanup.
#[cfg(unix)]
pub(super) struct PoolProfile(pub PathBuf);

#[cfg(unix)]
impl PoolProfile {
    pub(super) fn create(root: &Path) -> std::io::Result<Self> {
        use std::os::unix::fs::DirBuilderExt;
        let mut active = ACTIVE_PROFILES.lock().unwrap_or_else(|e| e.into_inner());
        let path = root.join(format!(
            "pool-{}-{:032x}",
            std::process::id(),
            rand::random::<u128>()
        ));
        let mut builder = std::fs::DirBuilder::new();
        builder.mode(0o700).create(&path)?;
        active
            .get_or_insert_with(Default::default)
            .insert(path.clone());
        Ok(Self(path))
    }
}

#[cfg(unix)]
impl Drop for PoolProfile {
    fn drop(&mut self) {
        // The profile stays registered until it is gone. Removing it takes long: not on an async worker (#7116).
        let path = std::mem::take(&mut self.0);
        let remove = move || {
            #[cfg(test)]
            tests::note_removal(&path);
            let _ = std::fs::remove_dir_all(&path);
            let mut active = ACTIVE_PROFILES.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(active) = active.as_mut() {
                active.remove(&path);
            }
        };
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => drop(runtime.spawn_blocking(remove)),
            Err(_) => remove(),
        }
    }
}

/// Removes a folder unless a running host owns it. The lock covers only the check: a pool profile is made under a
/// new random name, so a folder that is not in use here never comes into use.
fn remove_unless_in_use(path: &Path) -> std::io::Result<()> {
    #[cfg(test)]
    tests::note_removal(path);
    #[cfg(unix)]
    if path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix("pool-"))
        .and_then(|rest| rest.split_once('-'))
        .and_then(|(pid, _)| pid.parse::<libc::pid_t>().ok())
        .filter(|pid| *pid > 0)
        .is_some_and(|pid| {
            // Unknown errors are treated as alive; only ESRCH proves the owner is gone.
            (unsafe { libc::kill(pid, 0) }) == 0
                || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
        })
    {
        return Ok(());
    }
    let in_use = ACTIVE_PROFILES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|profiles| profiles.contains(path));
    if in_use {
        return Ok(());
    }
    std::fs::remove_dir_all(path)
}

/// Remove only old directories; never follow symlinks or remove recent or active work.
pub async fn remove_stale_dirs(root: &Path, prefix: &str) -> std::io::Result<()> {
    let mut entries = match tokio::fs::read_dir(root).await {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    while let Some(entry) = entries.next_entry().await? {
        if !entry.file_name().to_string_lossy().starts_with(prefix) {
            continue;
        }
        let metadata = entry.metadata().await?;
        if !entry.file_type().await?.is_dir() {
            continue;
        }
        let age = match prefix {
            // Whoever cleans this up holds the install lock, so nobody is using it.
            STAGING => 0,
            ".install-" => 3600,
            _ => 900,
        };
        if metadata.modified()?.elapsed().unwrap_or_default() >= Duration::from_secs(age) {
            // Deleting an old browser or profile takes long: not on an async worker (#7116).
            let path = entry.path();
            tokio::task::spawn_blocking(move || remove_unless_in_use(&path))
                .await
                .map_err(std::io::Error::other)??;
        }
    }
    Ok(())
}

/// Takes the lock that keeps two hosts from installing into one platform folder at once.
async fn lock_installs(platform_dir: &Path, wait: Duration) -> Result<BrowserLock, String> {
    let path = platform_dir.join(INSTALL_LOCK);
    let until = tokio::time::Instant::now() + wait;
    loop {
        match BrowserLock::try_take(&path, false) {
            Ok(Some(lock)) => return Ok(lock),
            Ok(None) if tokio::time::Instant::now() < until => {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            Ok(None) => return Err("Another GOAT host is still installing the browser.".into()),
            Err(e) => return Err(format!("Cannot lock the browser folder: {e}")),
        }
    }
}

/// Downloads, verifies and publishes the release, then removes its staging folder (download and partial unpack)
/// before returning, whether the install worked or not.
async fn install(cache_root: &Path, release: Release, url: &str) -> InstallResult {
    let platform = release.platform;
    let root = cache_root.join(platform.key);
    tokio::fs::create_dir_all(cache_root)
        .await
        .and_then(|()| create_plain_dirs(cache_root, Path::new(platform.key)))
        .map_err(|e| format!("Cannot create install directory: {e}"))?;
    let lock = lock_installs(&root, LOCK_WAIT).await?;
    if let Some(path) = chromium::installed(cache_root, platform, VERSION) {
        return Ok(path);
    }
    let old_root = cache_root.join(chromium::legacy_shell(platform).key);
    for (folder, prefix) in [(&root, STAGING), (&old_root, ".install-")] {
        remove_stale_dirs(folder, prefix)
            .await
            .map_err(|e| format!("Cannot clean browser staging directories: {e}"))?;
    }
    let staging_path = root.join(format!("{STAGING}{}", uuid::Uuid::new_v4()));
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut staging_dir = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        staging_dir.mode(0o700);
    }
    staging_dir
        .create(&staging_path)
        .map_err(|e| format!("Cannot create staging directory: {e}"))?;
    let staging = Staging {
        path: staging_path,
        lock: Some(lock),
    };
    let archive = staging.path.join("download.zip");
    let downloaded = download(release, url, &archive).await;
    let cache_root = cache_root.to_path_buf();
    // The unpacking owns the folder and the lock: it runs to its end even when nobody waits for this install any more.
    tokio::task::spawn_blocking(move || {
        let result = downloaded.and_then(|()| publish(&cache_root, platform, &archive, &staging));
        staging.remove();
        result
    })
    .await
    .map_err(|e| format!("Browser extraction stopped: {e}"))?
}

async fn download(release: Release, url: &str, archive: &Path) -> Result<(), String> {
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(archive)
        .await
        .map_err(|e| e.to_string())?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15 * 60))
        .build()
        .map_err(|e| e.to_string())?;
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Browser download failed: {e}"))?
        .error_for_status()
        .map_err(|e| format!("Browser download failed: {e}"))?;
    if response
        .content_length()
        .is_some_and(|n| n != release.bytes)
    {
        return Err("Browser download size did not match the pinned release.".into());
    }
    let mut hash = Sha256::new();
    let mut total = 0u64;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| format!("Browser download failed: {e}"))?
    {
        total = total
            .checked_add(chunk.len() as u64)
            .ok_or("Browser download is too large")?;
        if total > release.bytes.min(MAX_BYTES) {
            return Err("Browser download exceeded the pinned size.".into());
        }
        hash.update(&chunk);
        file.write_all(&chunk)
            .await
            .map_err(|e| format!("Cannot save browser download: {e}"))?;
    }
    let digest = hash.finalize();
    let digest_hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    if total != release.bytes || digest_hex != release.sha256 {
        return Err("Browser download failed its size or SHA-256 check.".into());
    }
    file.flush()
        .await
        .map_err(|e| format!("Cannot save browser download: {e}"))
}

/// Unpacks a verified archive and moves it into place.
fn publish(
    cache_root: &Path,
    platform: chromium::ShellPlatform,
    archive: &Path,
    staging: &Staging,
) -> InstallResult {
    let unpacked = staging.path.join("browser");
    let archive_root = format!("{}/", platform.key);
    extract(
        archive,
        &unpacked,
        &archive_root,
        platform.binary,
        MAX_BYTES,
    )?;
    let destination = cache_root.join(platform.key).join(VERSION);
    // A folder without a browser in it is what an interrupted deletion left.
    if std::fs::symlink_metadata(&destination).is_ok() {
        rename(&destination, &staging.path.join("broken"))
            .map_err(|e| format!("Cannot replace a broken browser installation: {e}"))?;
    }
    rename(&unpacked, &destination)
        .map_err(|e| format!("Cannot publish browser installation: {e}"))?;
    let older = chromium::older_versions(cache_root, platform);
    set_aside(cache_root, platform, older, &staging.path);
    chromium::installed(cache_root, platform, VERSION)
        .ok_or_else(|| "Installed browser is missing or not executable.".to_owned())
}

/// Renames a folder. Windows refuses that for as long as a virus scanner reads a file in it.
fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut retries = if cfg!(windows) { 20 } else { 0 };
    loop {
        match std::fs::rename(from, to) {
            Err(_) if retries > 0 => {
                retries -= 1;
                std::thread::sleep(Duration::from_millis(250));
            }
            result => return result,
        }
    }
}

/// Moves versions into `staging` and returns the folders of those that stay, mostly because a browser runs from them.
fn set_aside(
    cache_root: &Path,
    platform: chromium::ShellPlatform,
    versions: Vec<String>,
    staging: &Path,
) -> Vec<PathBuf> {
    let platform_dir = cache_root.join(platform.key);
    let mut kept = Vec::new();
    for version in versions {
        let lock = chromium::use_lock_path(&platform_dir, &version);
        let folder = platform_dir.join(&version);
        let aside = staging.join(format!("{}-{version}", platform.key));
        let unused = BrowserLock::try_take(&lock, false);
        if !matches!(unused, Ok(Some(_))) || std::fs::rename(&folder, aside).is_err() {
            kept.push(folder);
        }
    }
    kept
}

/// Installs the pinned Chrome because a person asked, also with GOAT2_BROWSER_AUTO_INSTALL=0. With `replace` an earlier
/// host's shell does not count as installed.
pub async fn install_now(data_dir: &Path, replace: bool) -> Result<PathBuf, String> {
    let (release, roots) = pinned_release_and_roots(data_dir)?;
    install_into(helper_roots(roots), release, replace, Managed::from_env()).await
}

async fn install_into(
    roots: Vec<PathBuf>,
    release: Release,
    replace: bool,
    managed: Managed,
) -> InstallResult {
    if managed == Managed::Off {
        return Err(MANAGED_OFF.to_owned());
    }
    match cached_executable(&roots, release) {
        Some(path) if !replace => Ok(path),
        _ => install(&install_root(roots, release)?, release, &release.url()).await,
    }
}

/// Every browser that GOAT installed on this host.
pub fn installed(data_dir: &Path) -> Result<Vec<PathBuf>, String> {
    let (release, roots) = pinned_release_and_roots(data_dir)?;
    let browsers = |root: &PathBuf| chromium::cached_browsers(root, release.platform);
    Ok(roots.iter().flat_map(browsers).collect())
}

/// Deletes the browsers that GOAT installed, or only an earlier host's shells. Returns the folders that stay.
pub async fn remove(data_dir: &Path, only_shells: bool) -> Result<Vec<PathBuf>, String> {
    let (release, roots) = pinned_release_and_roots(data_dir)?;
    remove_from(roots, release.platform, only_shells).await
}

async fn remove_from(
    roots: Vec<PathBuf>,
    chrome: chromium::ShellPlatform,
    only_shells: bool,
) -> Result<Vec<PathBuf>, String> {
    let shell = chromium::legacy_shell(chrome);
    let mut kept = Vec::new();
    for root in roots {
        let folder = root.join(chrome.key);
        if !folder.exists() && !root.join(shell.key).exists() {
            continue;
        }
        create_plain_dirs(&root, Path::new(chrome.key))
            .map_err(|e| format!("Cannot open the browser folder: {e}"))?;
        let lock = lock_installs(&folder, Duration::from_secs(5)).await?;
        for (folder, prefix) in [(&folder, STAGING), (&root.join(shell.key), ".install-")] {
            let left_over = remove_stale_dirs(folder, prefix).await;
            left_over.map_err(|e| format!("Cannot remove an unfinished download: {e}"))?;
        }
        let staging = folder.join(format!("{STAGING}{}", uuid::Uuid::new_v4()));
        let stay = tokio::task::spawn_blocking(move || {
            let _lock = lock;
            std::fs::create_dir(&staging)?;
            let kinds = [Some(shell), (!only_shells).then_some(chrome)];
            let stay: Vec<_> = (kinds.into_iter().flatten())
                .flat_map(|kind| set_aside(&root, kind, chromium::versions(&root, kind), &staging))
                .collect();
            std::fs::remove_dir_all(&staging).map(|()| stay)
        });
        let stay = stay.await.map_err(|e| e.to_string())?;
        kept.extend(stay.map_err(|e| format!("Cannot remove the browser: {e}"))?);
    }
    Ok(kept)
}

/// Creates the folders of `relative` below `base`, never through a link.
fn create_plain_dirs(base: &Path, relative: &Path) -> std::io::Result<()> {
    let mut folder = base.to_path_buf();
    for part in relative.components() {
        folder.push(part);
        // Another host may create the same folder at this moment.
        if let Err(error) = std::fs::create_dir(&folder)
            && !std::fs::symlink_metadata(&folder).is_ok_and(|found| found.is_dir())
        {
            return Err(error);
        }
    }
    Ok(())
}

/// Whether an unpacked tree holds only plain files and folders, and links of the archive that lead to something in it.
fn is_plain_tree(root: &Path, links: &HashMap<PathBuf, PathBuf>) -> std::io::Result<bool> {
    let real_root = std::fs::canonicalize(root)?;
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder)? {
            let path = entry?.path();
            let kind = std::fs::symlink_metadata(&path)?.file_type();
            let plain = if kind.is_symlink() {
                path.strip_prefix(root)
                    .is_ok_and(|rel| links.contains_key(rel))
                    && std::fs::canonicalize(&path).is_ok_and(|real| real.starts_with(&real_root))
            } else {
                kind.is_dir() || kind.is_file()
            };
            if !plain {
                return Ok(false);
            }
            if kind.is_dir() {
                folders.push(path);
            }
        }
    }
    Ok(true)
}

fn checked_relative(name: &str) -> Option<PathBuf> {
    if name.contains(['\\', '\0', ':']) {
        return None;
    }
    let path = Path::new(name);
    if path
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
    {
        return None;
    }
    Some(path.to_path_buf())
}

fn resolve_link(start: &Path, links: &HashMap<PathBuf, PathBuf>) -> bool {
    let mut current = start.to_path_buf();
    for _ in 0..40 {
        let parts: Vec<_> = current.components().collect();
        let mut prefix = PathBuf::new();
        let mut replaced = None;
        for (i, part) in parts.iter().enumerate() {
            prefix.push(part.as_os_str());
            if let Some(target) = links.get(&prefix) {
                let mut components: Vec<_> = prefix
                    .parent()
                    .unwrap_or(Path::new(""))
                    .components()
                    .map(|c| c.as_os_str().to_owned())
                    .collect();
                for c in target.components().chain(parts[i + 1..].iter().copied()) {
                    match c {
                        Component::Normal(v) => components.push(v.to_owned()),
                        Component::CurDir => {}
                        Component::ParentDir => {
                            if components.pop().is_none() {
                                return false;
                            }
                        }
                        _ => return false,
                    }
                }
                let mut next = PathBuf::new();
                for c in components {
                    next.push(c);
                }
                if next.as_os_str().is_empty() {
                    return false;
                }
                replaced = Some(next);
                break;
            }
        }
        match replaced {
            Some(next) => current = next,
            None => return true,
        }
    }
    false
}

fn extract(
    archive: &Path,
    destination: &Path,
    root: &str,
    expected: &str,
    limit: u64,
) -> Result<(), String> {
    let unsafe_entry = || "Browser archive contains an unexpected or unsafe entry.".to_string();
    let file = std::fs::File::open(archive).map_err(|e| e.to_string())?;
    let mut zip =
        zip::ZipArchive::new(file).map_err(|e| format!("Invalid browser archive: {e}"))?;
    std::fs::create_dir(destination).map_err(|e| e.to_string())?;
    let mut seen = HashSet::new();
    let mut links = HashMap::new();
    let mut found = false;
    let mut total = 0u64;
    for index in 0..zip.len() {
        let mut entry = zip
            .by_index(index)
            .map_err(|e| format!("Invalid browser archive entry: {e}"))?;
        let name = entry.name().map_err(|_| unsafe_entry())?;
        let relative = name.strip_prefix(root).ok_or_else(unsafe_entry)?;
        if relative.is_empty() {
            if !entry.is_dir() {
                return Err(unsafe_entry());
            }
            continue;
        }
        let rel = checked_relative(relative.trim_end_matches('/')).ok_or_else(unsafe_entry)?;
        if !seen.insert(rel.clone()) {
            return Err(unsafe_entry());
        }
        let mode = entry.unix_mode().unwrap_or(0);
        let kind = mode & 0o170000;
        let symlink = entry.is_symlink();
        if kind != 0
            && kind
                != if symlink {
                    0o120000
                } else if entry.is_dir() {
                    0o040000
                } else {
                    0o100000
                }
        {
            return Err(unsafe_entry());
        }
        let target = destination.join(&rel);
        if symlink {
            let mut link = String::new();
            (&mut entry)
                .take(4097)
                .read_to_string(&mut link)
                .map_err(|_| unsafe_entry())?;
            if link.is_empty() || link.len() > 4096 {
                return Err(unsafe_entry());
            }
            if link.contains(['\\', '\0', ':']) || Path::new(&link).is_absolute() {
                return Err(unsafe_entry());
            }
            links.insert(rel, PathBuf::from(link));
        } else if entry.is_dir() {
            create_plain_dirs(destination, &rel).map_err(|e| e.to_string())?;
        } else {
            create_plain_dirs(destination, rel.parent().ok_or_else(unsafe_entry)?)
                .map_err(|e| e.to_string())?;
            let mut output = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&target)
                .map_err(|e| e.to_string())?;
            // Counts what comes out, whatever size the archive declares.
            total += std::io::copy(&mut (&mut entry).take(limit - total + 1), &mut output)
                .map_err(|e| format!("Cannot unpack browser: {e}"))?;
            if total > limit {
                return Err("The unpacked browser is too large.".into());
            }
            #[cfg(unix)]
            if mode & 0o777 != 0 {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&target, std::fs::Permissions::from_mode(mode & 0o755))
                    .map_err(|e| e.to_string())?;
            }
            if rel == Path::new(expected) {
                found = true;
            }
        }
    }
    if !found {
        return Err(format!("Browser archive does not contain {expected}."));
    }
    for rel in links.keys() {
        if rel
            .ancestors()
            .skip(1)
            .any(|ancestor| links.contains_key(ancestor))
            || !resolve_link(rel, &links)
        {
            return Err(unsafe_entry());
        }
    }
    #[cfg(not(unix))]
    if !links.is_empty() {
        return Err("Browser archive contains unsupported symbolic links.".into());
    }
    #[cfg(unix)]
    for (rel, link) in &links {
        create_plain_dirs(destination, rel.parent().ok_or_else(unsafe_entry)?)
            .and_then(|()| std::os::unix::fs::symlink(link, destination.join(rel)))
            .map_err(|e| e.to_string())?;
    }
    match is_plain_tree(destination, &links) {
        Ok(true) => Ok(()),
        Ok(false) => Err(unsafe_entry()),
        Err(e) => Err(format!("Cannot check the unpacked browser: {e}")),
    }
}

#[cfg(test)]
#[path = "browser_install_tests.rs"]
pub(super) mod tests;
