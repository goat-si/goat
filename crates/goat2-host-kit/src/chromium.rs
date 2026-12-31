//! One Chromium lookup shared by html.preview (goat2-host-assets `html_render`) and the headless
//! Rust DirectCDP backend (goat2-host-screen), so both read the same overrides, candidate list and
//! browser cache (R2 057, `docs/design/devlog/2026-12-08-r2-057-chromium-cache-unify.md`).
//!
//! GOAT installs full Chrome for Testing into `<root>/chrome-<platform>/<version>`. A `chrome-headless-shell` that an
//! earlier host put into `<root>/<platform>/<version>` is still used.
//!
//! The download and unzip stay in goat2-host-assets; this module only names paths and inspects the disk. The
//! DirectCDP uses these same candidate lists for system browser discovery.

use std::cmp::Ordering;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// Explicit Chrome/Chromium executable for the browser helper and html.preview.
pub const ENV_EXECUTABLE: &str = "GOAT2_BROWSER_HELPER_EXECUTABLE";
/// Root of GOAT's browser cache (`<root>/<platform>/<version>/<binary>`).
pub const ENV_CACHE_DIR: &str = "GOAT2_CHROME_HEADLESS_SHELL_DIR";
/// `0` (or `false`, `off`, `no`) turns off the one-time browser download for hermetic tests and
/// offline hosts; the browser helper and html.preview then only use a browser that is already there.
pub const ENV_AUTO_INSTALL: &str = "GOAT2_BROWSER_AUTO_INSTALL";
/// `0` (or `false`, `off`, `no`) keeps GOAT from downloading or running a browser of its own; an explicit, Playwright or
/// system browser is still used.
pub const ENV_MANAGED_CHROME: &str = "GOAT2_MANAGED_CHROME";
/// The Chrome for Testing release GOAT installs.
pub const PINNED_VERSION: &str = "157.0.8103.78";

/// Whether a switch that is on by default is on, given its value.
pub fn switch_is_on(value: Option<&OsStr>) -> bool {
    let Some(value) = value.and_then(OsStr::to_str) else {
        return true;
    };
    !matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "0" | "false" | "off" | "no"
    )
}

/// Whether GOAT may use a browser of its own ([ENV_MANAGED_CHROME]).
pub fn managed_chrome_enabled() -> bool {
    switch_is_on(std::env::var_os(ENV_MANAGED_CHROME).as_deref())
}

/// A platform folder, named like the release archive, and the browser binary inside each version folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShellPlatform {
    pub key: &'static str,
    pub binary: &'static str,
}

/// Platform folder for `std::env::consts` style `os` and `arch` values.
pub fn shell_platform(os: &str, arch: &str) -> Option<ShellPlatform> {
    const MAC: &str = "Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing";
    let (key, binary) = match (os, arch) {
        ("linux", "x86_64") => ("chrome-linux64", "chrome"),
        ("linux", "aarch64") => ("chrome-linux-arm64", "chrome"),
        ("macos", "aarch64") => ("chrome-mac-arm64", MAC),
        ("macos", "x86_64") => ("chrome-mac-x64", MAC),
        ("windows", "x86") => ("chrome-win32", "chrome.exe"),
        ("windows", "x86_64" | "aarch64") => ("chrome-win64", "chrome.exe"),
        _ => return None,
    };
    Some(ShellPlatform { key, binary })
}

/// The `chrome-headless-shell` folder and binary that earlier hosts installed for `platform`.
pub fn legacy_shell(platform: ShellPlatform) -> ShellPlatform {
    ShellPlatform {
        key: platform.key.trim_start_matches("chrome-"),
        binary: if platform.binary.ends_with(".exe") {
            "chrome-headless-shell.exe"
        } else {
            "chrome-headless-shell"
        },
    }
}

/// Platform folder of this build.
pub fn current_shell_platform() -> Option<ShellPlatform> {
    shell_platform(std::env::consts::OS, std::env::consts::ARCH)
}

/// `path` joined onto the current directory when relative (unchanged if that directory is unknown).
pub fn absolute(path: &Path) -> PathBuf {
    if path.is_absolute() {
        return path.to_path_buf();
    }
    std::env::current_dir()
        .map(|cwd| cwd.join(path))
        .unwrap_or_else(|_| path.to_path_buf())
}

/// `<data_dir>/tools/chrome-headless-shell`.
pub fn default_cache_root(data_dir: &Path) -> PathBuf {
    data_dir.join("tools").join("chrome-headless-shell")
}

/// Cache roots in lookup order: the `GOAT2_CHROME_HEADLESS_SHELL_DIR` value when set, then the data
/// directory's default root. Both absolute and without duplicates; the first is where an install goes.
pub fn cache_roots(data_dir: &Path, override_dir: Option<&OsStr>) -> Vec<PathBuf> {
    let mut roots = Vec::with_capacity(2);
    if let Some(dir) = override_dir.filter(|v| !v.is_empty()) {
        roots.push(absolute(Path::new(dir)));
    }
    let default = absolute(&default_cache_root(data_dir));
    if !roots.contains(&default) {
        roots.push(default);
    }
    roots
}

/// `<root>/<platform>/<PINNED_VERSION>/<binary>`.
pub fn pinned_shell(root: &Path, platform: ShellPlatform) -> PathBuf {
    root.join(platform.key)
        .join(PINNED_VERSION)
        .join(platform.binary)
}

/// A regular file (symlinks followed) that is executable on Unix.
pub fn is_runnable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    meta.is_file() && has_exec_bit(&meta)
}

/// [is_runnable], and nothing that a fenced agent could have changed. GOAT gives a browser what agents must not see, and a browser
/// cannot run behind the Vault fence, because it puts up a sandbox of its own.
pub fn is_trusted(path: &Path) -> bool {
    is_runnable(path) && !goat2_engine_api::vault_fence::agent_writable(path)
}

#[cfg(unix)]
fn has_exec_bit(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn has_exec_bit(_meta: &std::fs::Metadata) -> bool {
    true
}

/// A real folder, not a symlink.
fn is_plain_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_dir())
}

/// A regular executable file that is not itself a symlink.
fn is_plain_executable(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file() && has_exec_bit(&m))
}

/// Dotted version names, highest first; numeric segments compare as numbers, others as text.
fn compare_versions_desc(a: &str, b: &str) -> Ordering {
    let (mut pa, mut pb) = (a.split('.'), b.split('.'));
    loop {
        match (pa.next(), pb.next()) {
            (None, None) => return Ordering::Equal,
            (sa, sb) => {
                let (sa, sb) = (sa.unwrap_or("0"), sb.unwrap_or("0"));
                let ordering = match (sa.parse::<u64>(), sb.parse::<u64>()) {
                    (Ok(na), Ok(nb)) if na != nb => nb.cmp(&na),
                    _ => sb.cmp(sa),
                };
                if ordering != Ordering::Equal {
                    return ordering;
                }
            }
        }
    }
}

/// A release version: four numbers.
fn is_version(name: &str) -> bool {
    let is_number = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    name.split('.').count() == 4 && name.split('.').all(is_number)
}

/// The binary of one installed version, when it and every folder below `root` are no links.
pub fn installed(root: &Path, platform: ShellPlatform, version: &str) -> Option<PathBuf> {
    let binary = Path::new(platform.binary);
    let path = root.join(platform.key).join(version).join(binary);
    let folders = binary.components().count() + 1;
    let plain = path.ancestors().skip(1).take(folders).all(is_plain_dir);
    (plain && is_plain_executable(&path)).then_some(path)
}

/// The version folders of one platform folder, in no order. None through a link.
pub fn versions(root: &Path, platform: ShellPlatform) -> Vec<String> {
    let folder = root.join(platform.key);
    if !is_plain_dir(&folder) {
        return Vec::new();
    }
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| is_version(name))
        .collect()
}

/// The installed versions of `platform` that are older than the pinned one.
pub fn older_versions(root: &Path, platform: ShellPlatform) -> Vec<String> {
    let mut older = versions(root, platform);
    older.retain(|version| compare_versions_desc(PINNED_VERSION, version) == Ordering::Less);
    older
}

/// The newest cached browser under `root` (the pinned version first), refusing links. At the same version an
/// earlier host's shell wins, because the AppArmor profile of its machine may name only that binary. GOAT checked the
/// size and SHA-256 of what it unpacked; this lookup does not hash it again.
pub fn cached_shell(root: &Path, platform: ShellPlatform) -> Option<PathBuf> {
    cached_browsers(root, platform).into_iter().next()
}

/// Every browser that [cached_shell] chooses from, the best first.
pub fn cached_browsers(root: &Path, platform: ShellPlatform) -> Vec<PathBuf> {
    if !is_plain_dir(root) {
        return Vec::new();
    }
    let mut found: Vec<(String, ShellPlatform)> = Vec::new();
    for kind in [legacy_shell(platform), platform] {
        found.extend(
            versions(root, kind)
                .into_iter()
                .map(|version| (version, kind)),
        );
    }
    found.sort_by(|(a, _), (b, _)| {
        (b == PINNED_VERSION)
            .cmp(&(a == PINNED_VERSION))
            .then_with(|| compare_versions_desc(a, b))
    });
    found
        .into_iter()
        .filter_map(|(version, kind)| installed(root, kind, &version))
        .collect()
}

/// [cached_shell] for the pinned version only. `root` itself may be a link.
pub fn pinned_cached_shell(root: &Path, platform: ShellPlatform) -> Option<PathBuf> {
    [legacy_shell(platform), platform]
        .into_iter()
        .find_map(|kind| installed(root, kind, PINNED_VERSION))
}

/// A lock between the hosts that share a cache root. It ends with its holder, also when that process dies. Its file is
/// never deleted, or two holders could lock two files of the same name.
#[derive(Debug)]
pub struct BrowserLock(std::fs::File);

impl Drop for BrowserLock {
    /// A child forked at this moment holds a copy of the open file until it execs, which would keep the lock.
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

impl BrowserLock {
    /// Takes the lock at `path`, or None while a holder rules it out. A link is refused.
    pub fn try_take(path: &Path, shared: bool) -> std::io::Result<Option<Self>> {
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let file = options.open(path)?;
        if !std::fs::symlink_metadata(path)?.is_file() {
            return Err(std::io::Error::other("the lock is not a regular file"));
        }
        let taken = if shared {
            file.try_lock_shared()
        } else {
            file.try_lock()
        };
        match taken {
            Ok(()) => Ok(Some(Self(file))),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(error)) => Err(error),
        }
    }
}

/// The lock that a running browser of `version` shares, and that whoever deletes this version takes alone.
pub fn use_lock_path(platform_dir: &Path, version: &str) -> PathBuf {
    platform_dir.join(format!(".use-{version}"))
}

/// Keeps the files of a browser that GOAT installed while it runs. None for any other browser, and in a cache that
/// takes no lock file, where no host can delete a version either. An error when this version is being deleted.
pub fn use_lock(executable: &Path) -> std::io::Result<Option<BrowserLock>> {
    let Some(platform) = current_shell_platform() else {
        return Ok(None);
    };
    let keys = [platform.key, legacy_shell(platform).key];
    let place = executable.ancestors().skip(1).find_map(|dir| {
        let version = dir.file_name()?.to_str().filter(|name| is_version(name))?;
        let platform_dir = dir.parent()?;
        let key = platform_dir.file_name()?.to_str()?;
        keys.contains(&key)
            .then(|| use_lock_path(platform_dir, version))
    });
    let Some(Ok(lock)) = place.map(|path| BrowserLock::try_take(&path, true)) else {
        return Ok(None);
    };
    if lock.is_none() || !is_runnable(executable) {
        return Err(std::io::ErrorKind::NotFound.into());
    }
    Ok(lock)
}

/// Why Chrome ended because of its own sandbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SandboxProblem {
    Root,
    Blocked,
}

impl SandboxProblem {
    /// Reads what Chrome wrote to stderr.
    pub fn find(stderr: &str, root: bool) -> Option<Self> {
        let blocked = stderr.contains("No usable sandbox");
        if stderr.contains("Running as root without --no-sandbox") || (root && blocked) {
            return Some(Self::Root);
        }
        blocked.then_some(Self::Blocked)
    }

    /// What a person can do about it.
    pub const fn help(self) -> &'static str {
        match self {
            Self::Root => {
                "GOAT server is running as root; Chrome's sandbox cannot start. Run GOAT as a nonroot user. Otherwise set `GOAT_SERVER_BROWSER_SANDBOX=0` in the GOAT server's environment and restart the server; this disables Chrome's sandbox. `goat browser setup` cannot fix root sandboxing"
            }
            Self::Blocked => {
                "This host blocks the sandbox GOAT's browser runs in (AppArmor on Ubuntu 23.10+). Install an AppArmor profile at /etc/apparmor.d/goat-chrome-headless-shell containing:\nabi <abi/4.0>,\ninclude <tunables/global>\nprofile goat-chrome-headless-shell /**/tools/chrome-headless-shell/*/*/{chrome,chrome-headless-shell} flags=(unconfined) {\n  userns,\n  include if exists <local/goat-chrome-headless-shell>\n  include if exists <local/t3-chrome-headless-shell>\n}\nThen run `sudo apparmor_parser -r /etc/apparmor.d/goat-chrome-headless-shell` and try again. If using a system browser, its executable needs a matching AppArmor profile"
            }
        }
    }
}

const LINUX_BROWSERS: &[&str] = &[
    "/usr/bin/google-chrome-stable",
    "/usr/bin/google-chrome",
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
    "/snap/bin/chromium",
    "/usr/bin/microsoft-edge",
    "/usr/bin/microsoft-edge-stable",
    "/usr/bin/brave-browser",
    "/usr/local/bin/google-chrome",
];

const MACOS_BROWSERS: &[&str] = &[
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/Applications/Chromium.app/Contents/MacOS/Chromium",
    "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
    "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
];

/// Under each Windows root, in this order (every root for one browser before the next browser).
const WINDOWS_BROWSERS: &[&[&str]] = &[
    &["Google", "Chrome", "Application", "chrome.exe"],
    &["Chromium", "Application", "chrome.exe"],
    &["Microsoft", "Edge", "Application", "msedge.exe"],
    &["BraveSoftware", "Brave-Browser", "Application", "brave.exe"],
];

const WINDOWS_ROOTS: &[&str] = &["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"];

const UNIX_PATH_NAMES: &[&str] = &[
    "google-chrome",
    "google-chrome-stable",
    "chromium",
    "chromium-browser",
    "chrome",
];
const WINDOWS_PATH_NAMES: &[&str] = &["chrome.exe", "chromium.exe"];

/// Installed Chrome-family browsers for `os` in lookup order: fixed install locations, then names in
/// absolute PATH folders. `env` reads variables (Windows roots, PATH).
pub fn system_candidates(os: &str, env: &dyn Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = match os {
        "linux" => LINUX_BROWSERS.iter().map(PathBuf::from).collect(),
        "macos" => MACOS_BROWSERS.iter().map(PathBuf::from).collect(),
        "windows" => {
            let mut roots: Vec<PathBuf> = Vec::new();
            for key in WINDOWS_ROOTS {
                if let Some(root) = env(key).filter(|v| !v.is_empty()).map(PathBuf::from)
                    && !roots.contains(&root)
                {
                    roots.push(root);
                }
            }
            WINDOWS_BROWSERS
                .iter()
                .flat_map(|parts| {
                    roots.iter().map(|root| {
                        parts
                            .iter()
                            .fold(root.clone(), |path, part| path.join(part))
                    })
                })
                .collect()
        }
        _ => Vec::new(),
    };
    let names = if os == "windows" {
        WINDOWS_PATH_NAMES
    } else {
        UNIX_PATH_NAMES
    };
    if let Some(path) = env("PATH") {
        for dir in goat2_engine_api::path_env::executable_folders(&path) {
            if dir.is_absolute() {
                candidates.extend(names.iter().map(|name| dir.join(name)));
            }
        }
    }
    candidates
}

/// The first installed system browser for this build, read from the process environment.
pub fn system_browser() -> Option<PathBuf> {
    system_candidates(std::env::consts::OS, &|key| std::env::var_os(key))
        .into_iter()
        .find(|path| is_trusted(path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const LINUX: ShellPlatform = ShellPlatform {
        key: "chrome-linux64",
        binary: "chrome",
    };

    fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let map: HashMap<String, OsString> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), OsString::from(v)))
            .collect();
        move |key| map.get(key).cloned()
    }

    #[test]
    fn platform_keys_cover_the_pinned_release_targets() {
        for on in [None, Some("1"), Some("")] {
            assert!(switch_is_on(on.map(OsStr::new)), "{on:?}");
        }
        for off in ["0", "false", " OFF ", "No"] {
            assert!(!switch_is_on(Some(OsStr::new(off))), "{off}");
        }
        assert_eq!(shell_platform("linux", "x86_64"), Some(LINUX));
        let mac = shell_platform("macos", "aarch64").unwrap();
        assert_eq!(mac.key, "chrome-mac-arm64");
        let (key, binary) = ("chrome-win64", "chrome.exe");
        let windows = ShellPlatform { key, binary };
        assert_eq!(shell_platform("windows", "aarch64"), Some(windows));
        let (key, binary) = ("win64", "chrome-headless-shell.exe");
        assert_eq!(legacy_shell(windows), ShellPlatform { key, binary });
        assert_eq!(shell_platform("linux", "x86"), None);
        assert_eq!(shell_platform("freebsd", "x86_64"), None);
    }

    #[test]
    fn cache_roots_put_the_override_first_and_drop_duplicates() {
        // A leading slash alone is drive-relative on Windows.
        let root = std::env::current_dir().unwrap();
        let data = root.join("data");
        let data = data.as_path();
        let default = data.join("tools/chrome-headless-shell");
        let shared = root.join("shared/shell");
        for only_default in [None, Some(OsStr::new("")), Some(default.as_os_str())] {
            assert_eq!(cache_roots(data, only_default), vec![default.clone()]);
        }
        let both = cache_roots(data, Some(shared.as_os_str()));
        assert_eq!(both, [shared, default]);
        let relative = cache_roots(data, Some(OsStr::new("rel/shell")));
        assert!(relative[0].is_absolute() && relative[0].ends_with("rel/shell"));
    }

    #[cfg(unix)]
    fn shell(root: &Path, version: &str, mode: u32) -> PathBuf {
        browser(root, LINUX, version, mode)
    }

    #[cfg(unix)]
    fn browser(root: &Path, platform: ShellPlatform, version: &str, mode: u32) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let bin = root.join(platform.key).join(version).join(platform.binary);
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::write(&bin, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(mode)).unwrap();
        bin
    }

    #[cfg(unix)]
    #[test]
    fn cached_shell_prefers_the_pin_then_the_newest_plain_executable() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("cache");
        assert_eq!(cached_shell(&root, LINUX), None);
        let old = shell(&root, "100.0.0.1", 0o755);
        assert_eq!(cached_shell(&root, LINUX), Some(old));
        let newer = shell(&root, "999.0.0.1", 0o755);
        assert_eq!(cached_shell(&root, LINUX), Some(newer));
        let pinned = shell(&root, PINNED_VERSION, 0o755);
        assert_eq!(cached_shell(&root, LINUX), Some(pinned.clone()));
        assert_eq!(pinned, pinned_shell(&root, LINUX));
        assert_eq!(older_versions(&root, LINUX), ["100.0.0.1"]);

        // An earlier host's shell of the same version stays in use, an outdated one does not.
        let old_shell = legacy_shell(LINUX);
        browser(&root, old_shell, "156.0.0.0", 0o755);
        assert_eq!(cached_shell(&root, LINUX), Some(pinned));
        let same = browser(&root, old_shell, PINNED_VERSION, 0o755);
        assert_eq!(cached_shell(&root, LINUX), Some(same.clone()));
        assert_eq!(pinned_cached_shell(&root, LINUX), Some(same));
    }

    #[cfg(unix)]
    #[test]
    fn a_running_browser_keeps_its_version_until_it_ends() {
        let tmp = tempfile::tempdir().unwrap();
        let platform = current_shell_platform().unwrap();
        for kind in [platform, legacy_shell(platform)] {
            let bin = browser(tmp.path(), kind, "100.0.0.1", 0o755);
            let path = use_lock_path(&tmp.path().join(kind.key), "100.0.0.1");
            let running = [use_lock(&bin).unwrap(), use_lock(&bin).unwrap()];
            assert!(running.iter().all(Option::is_some), "browsers share it");
            assert!(BrowserLock::try_take(&path, false).unwrap().is_none());
            drop(running);
            let deleting = BrowserLock::try_take(&path, false).unwrap();
            assert!(deleting.is_some() && use_lock(&bin).is_err());
        }
        assert!(use_lock(Path::new("/usr/bin/chromium")).unwrap().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn cached_shell_refuses_links_dot_folders_and_non_executables() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("cache");
        shell(&root, "200.0.0.0", 0o644);
        shell(&root, ".install-1", 0o755);
        let outside = shell(&tmp.path().join("outside"), "1.0.0.0", 0o755);
        let versions = root.join(LINUX.key);
        std::fs::create_dir(versions.join("300.0.0.0")).unwrap();
        symlink(&outside, versions.join("300.0.0.0/chrome")).unwrap();
        symlink(outside.parent().unwrap(), versions.join("400.0.0.0")).unwrap();
        assert_eq!(cached_shell(&root, LINUX), None);

        let linked_root = tmp.path().join("linked-root");
        symlink(tmp.path().join("outside"), &linked_root).unwrap();
        assert_eq!(cached_shell(&linked_root, LINUX), None);

        let good = shell(&root, "150.0.0.0", 0o755);
        assert_eq!(cached_shell(&root, LINUX), Some(good));
    }

    #[test]
    fn windows_candidates_list_each_browser_across_roots_before_the_next() {
        let env = env_of(&[
            ("PROGRAMFILES", "C:/PF"),
            ("PROGRAMFILES(X86)", "C:/PF86"),
            ("LOCALAPPDATA", "C:/PF"),
        ]);
        let list = system_candidates("windows", &env);
        let names: Vec<String> = list
            .iter()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .collect();
        assert_eq!(
            names,
            [
                "C:/PF/Google/Chrome/Application/chrome.exe",
                "C:/PF86/Google/Chrome/Application/chrome.exe",
                "C:/PF/Chromium/Application/chrome.exe",
                "C:/PF86/Chromium/Application/chrome.exe",
                "C:/PF/Microsoft/Edge/Application/msedge.exe",
                "C:/PF86/Microsoft/Edge/Application/msedge.exe",
                "C:/PF/BraveSoftware/Brave-Browser/Application/brave.exe",
                "C:/PF86/BraveSoftware/Brave-Browser/Application/brave.exe",
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn unix_candidates_try_fixed_paths_then_absolute_path_folders() {
        let env = env_of(&[("PATH", "relative/bin:/opt/b")]);
        let list = system_candidates("linux", &env);
        assert_eq!(
            &list[..LINUX_BROWSERS.len()],
            &LINUX_BROWSERS.iter().map(PathBuf::from).collect::<Vec<_>>()[..]
        );
        assert_eq!(
            &list[LINUX_BROWSERS.len()..],
            &UNIX_PATH_NAMES
                .iter()
                .map(|n| Path::new("/opt/b").join(n))
                .collect::<Vec<_>>()[..]
        );
        let mac: Vec<_> = MACOS_BROWSERS.iter().map(PathBuf::from).collect();
        assert_eq!(system_candidates("macos", &env_of(&[])), mac);
        assert!(system_candidates("freebsd", &env_of(&[])).is_empty());
    }

    #[test]
    fn candidates_start_with_chrome_and_name_each_browser_once() {
        let folder = std::env::current_dir().unwrap();
        let path = folder.to_str().unwrap();
        let pairs = [("PROGRAMFILES", "/programs"), ("PATH", path)];
        let env = env_of(&pairs);
        for (os, first) in [
            ("linux", LINUX_BROWSERS[0]),
            ("macos", MACOS_BROWSERS[0]),
            ("windows", "/programs/Google/Chrome/Application/chrome.exe"),
        ] {
            let mut candidates = system_candidates(os, &env);
            assert_eq!(candidates[0], Path::new(first), "{os}");
            assert!(first.to_lowercase().contains("chrome"), "{os}");
            let all = candidates.len();
            candidates.sort();
            candidates.dedup();
            assert_eq!(candidates.len(), all, "{os}");
        }
    }
}
