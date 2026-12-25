//! Browser discovery and pinned Chrome for Testing installation for HTML preview.
//!
//! Paths, overrides and the system candidate list come from `goat2_host_kit::chromium`, which the
//! Rust DirectCDP backend reads too, so both use one `chrome-headless-shell` cache.
//!
//! The download is untrusted until both its length and digest match the pinned release. Extract
//! into a private staging directory, reject escaping paths and links, then publish by rename.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::io::AsyncWriteExt;

use goat2_host_kit::chromium;
use sha2::{Digest, Sha256};

const VERSION: &str = chromium::PINNED_VERSION;
const INSTALLING: &str = "GOAT is installing its headless browser. Try again in a minute.";
const AUTO_INSTALL_OFF: &str = "GOAT's headless browser is not installed and its automatic download is turned off (GOAT2_BROWSER_AUTO_INSTALL=0).";
const MAX_UNPACKED: u64 = 1024 * 1024 * 1024;

#[derive(Clone, Copy)]
struct Release {
    platform: &'static str,
    binary: &'static str,
    bytes: u64,
    sha256: &'static str,
}

fn release(os: &str, arch: &str) -> Option<Release> {
    let shell = chromium::shell_platform(os, arch)?;
    let (bytes, sha256) = match shell.key {
        "linux64" => (
            127_965_683,
            "f90329720fb61e5a76da9b6b509b6ad12a484c9c5df0359403e935177c6d153a",
        ),
        "linux-arm64" => (
            128_047_138,
            "912fbf877e53de34d7b3cca5104f3b95607d41bd35412ccc6cd2a599ff0c0dbf",
        ),
        "mac-arm64" => (
            104_822_985,
            "17bf66d53c1b1104dcb641c5b331cd4ac5d200c778f5feed0934a0b92deaf8d6",
        ),
        "mac-x64" => (
            110_132_547,
            "f1a6a9561eaf1f409849538de663695d36d72fbf1ebca4d42e47c7b5f2a157f3",
        ),
        "win32" => (
            120_403_126,
            "d9829c59dcc79d9e6e920f8ab841f2a9a055dcf54229d756ac0b42dfec303910",
        ),
        "win64" => (
            126_047_001,
            "2138c1583d25d6f3abec5269943b2f430207d87a539895aa9e90cc4697ec0e1f",
        ),
        _ => return None,
    };
    Some(Release {
        platform: shell.key,
        binary: shell.binary,
        bytes,
        sha256,
    })
}

impl Release {
    fn url(self) -> String {
        format!(
            "https://storage.googleapis.com/chrome-for-testing-public/{VERSION}/{0}/chrome-headless-shell-{0}.zip",
            self.platform
        )
    }
    /// `<cache root>/<platform>/<VERSION>/<binary>`.
    fn executable(self, cache_root: &Path) -> PathBuf {
        chromium::pinned_shell(
            cache_root,
            chromium::ShellPlatform {
                key: self.platform,
                binary: self.binary,
            },
        )
    }
}

fn runnable(path: &Path) -> bool {
    chromium::is_runnable(path)
}

/// The installed pinned shell in the first cache root that has one. Only the pinned version counts, so
/// a pin bump still brings a fresh browser for untrusted HTML.
fn cached_executable(roots: &[PathBuf], release: Release) -> Option<PathBuf> {
    roots
        .iter()
        .map(|root| release.executable(root))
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

/// Installs the pinned `chrome-headless-shell` into the first cache root once and waits for it: the headless
/// Rust DirectCDP backend calls this on first use when it found no explicit, system or cached browser. A cached pinned
/// shell is returned without any download; concurrent callers (and a running html.preview install) share one
/// download. Refuses without touching the network when `GOAT2_BROWSER_AUTO_INSTALL=0`.
pub async fn ensure_headless_shell(data_dir: &Path) -> Result<PathBuf, String> {
    let (release, roots) = pinned_release_and_roots(data_dir)?;
    // Only the first root counts: it is the one root the helper is told about (GOAT2_CHROME_HEADLESS_SHELL_DIR), so a
    // shell in the data directory's root behind an override would be invisible to it.
    let roots = helper_roots(roots);
    ensure_in(
        roots,
        release,
        release.url(),
        chromium::auto_install_enabled(),
    )
    .await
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
    auto_install: bool,
) -> Result<PathBuf, String> {
    if let Some(path) = cached_executable(&roots, release) {
        return Ok(path);
    }
    if !auto_install {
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
/// backend), else a system browser, else the pinned shell in the `GOAT2_CHROME_HEADLESS_SHELL_DIR` root
/// or the data directory's root. Otherwise starts one background install per cache root (into the
/// first root, the one DirectCDP uses; shared with [ensure_headless_shell]) and
/// immediately returns a retryable message; failures remain visible. `GOAT2_BROWSER_AUTO_INSTALL=0`
/// refuses instead of downloading.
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
    let (release, roots) = pinned_release_and_roots(data_dir)?;
    if let Some(path) = cached_executable(&roots, release) {
        return Ok(path);
    }
    if !chromium::auto_install_enabled() {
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

struct Staging(PathBuf);
impl Drop for Staging {
    fn drop(&mut self) {
        let path = self.0.clone();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn_blocking(move || {
                let _ = std::fs::remove_dir_all(path);
            });
        }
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
        let age = if prefix == ".install-" { 3600 } else { 900 };
        if metadata.modified()?.elapsed().unwrap_or_default() > Duration::from_secs(age) {
            // Deleting an old browser or profile takes long: not on an async worker (#7116).
            let path = entry.path();
            tokio::task::spawn_blocking(move || remove_unless_in_use(&path))
                .await
                .map_err(std::io::Error::other)??;
        }
    }
    Ok(())
}

/// Downloads, verifies and publishes the release, then removes its staging folder (download and partial unpack)
/// before returning, whether the install worked or not.
async fn install(cache_root: &Path, release: Release, url: &str) -> Result<PathBuf, String> {
    let mut staging = None;
    let result = install_staged(cache_root, release, url, &mut staging).await;
    if let Some(staging) = staging.take() {
        let removed = staging.0.clone();
        // Disarm the drop fallback: this removal is awaited.
        std::mem::forget(staging);
        let cleanup = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(removed)).await;
        if !matches!(cleanup, Ok(Ok(()))) {
            // The next install removes staging folders older than an hour (remove_stale_dirs).
            tracing::warn!("browser install: could not remove its staging folder");
        }
    }
    result
}

async fn install_staged(
    cache_root: &Path,
    release: Release,
    url: &str,
    staging_slot: &mut Option<Staging>,
) -> Result<PathBuf, String> {
    let executable = release.executable(cache_root);
    let destination = executable
        .parent()
        .ok_or("Invalid browser install path")?
        .to_path_buf();
    let root = destination.parent().ok_or("Invalid browser install root")?;
    tokio::fs::create_dir_all(root)
        .await
        .map_err(|e| format!("Cannot create install directory: {e}"))?;
    remove_stale_dirs(root, ".install-")
        .await
        .map_err(|e| format!("Cannot clean browser staging directories: {e}"))?;
    let staging_path = root.join(format!(".install-{:032x}", rand::random::<u128>()));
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
    let staging = staging_slot.insert(Staging(staging_path));
    let archive_path = staging.0.join("download.zip");
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&archive_path)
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
        if total > release.bytes {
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
        .map_err(|e| format!("Cannot save browser download: {e}"))?;
    drop(file);
    let unpacked = staging.0.join("browser");
    let expected = executable
        .file_name()
        .ok_or("Invalid executable name")?
        .to_string_lossy()
        .into_owned();
    let extract_root = format!("chrome-headless-shell-{}/", release.platform);
    let extract_path = unpacked.clone();
    tokio::task::spawn_blocking(move || {
        extract(&archive_path, &extract_path, &extract_root, &expected)
    })
    .await
    .map_err(|e| format!("Browser extraction stopped: {e}"))??;
    match std::fs::rename(&unpacked, &destination) {
        Ok(()) => {}
        Err(_) if runnable(&executable) => return Ok(executable),
        Err(e) => return Err(format!("Cannot publish browser installation: {e}")),
    }
    if !runnable(&executable) {
        return Err("Installed browser is missing or not executable.".into());
    }
    Ok(executable)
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

fn extract(archive: &Path, destination: &Path, root: &str, expected: &str) -> Result<(), String> {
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
        total = total.checked_add(entry.size()).ok_or_else(unsafe_entry)?;
        if total > MAX_UNPACKED {
            return Err(unsafe_entry());
        }
        let target = destination.join(&rel);
        if symlink {
            if entry.size() == 0 || entry.size() > 4096 {
                return Err(unsafe_entry());
            }
            let mut link = String::new();
            entry
                .read_to_string(&mut link)
                .map_err(|_| unsafe_entry())?;
            if link.contains(['\\', '\0', ':']) || Path::new(&link).is_absolute() {
                return Err(unsafe_entry());
            }
            links.insert(rel, PathBuf::from(link));
        } else if entry.is_dir() {
            std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
        } else {
            std::fs::create_dir_all(target.parent().ok_or_else(unsafe_entry)?)
                .map_err(|e| e.to_string())?;
            let mut output = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&target)
                .map_err(|e| e.to_string())?;
            std::io::copy(&mut entry, &mut output)
                .map_err(|e| format!("Cannot unpack browser: {e}"))?;
            #[cfg(unix)]
            if mode & 0o777 != 0 {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&target, std::fs::Permissions::from_mode(mode & 0o777))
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
    for (rel, link) in links {
        let target = destination.join(rel);
        std::fs::create_dir_all(target.parent().ok_or_else(unsafe_entry)?)
            .map_err(|e| e.to_string())?;
        std::os::unix::fs::symlink(link, target).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "browser_install_tests.rs"]
pub(super) mod tests;
