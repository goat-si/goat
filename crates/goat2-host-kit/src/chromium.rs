//! One Chromium lookup shared by html.preview (goat2-host-assets `html_render`) and the headless
//! Rust DirectCDP backend (goat2-host-screen), so both read the same overrides, candidate list and
//! `chrome-headless-shell` cache (R2 057, `docs/design/devlog/2026-12-08-r2-057-chromium-cache-unify.md`).
//!
//! The download and unzip stay in goat2-host-assets; this module only names paths and inspects the disk. The
//! DirectCDP uses these same candidate lists for system browser discovery.

use std::cmp::Ordering;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// Explicit Chrome/Chromium executable for the browser helper and html.preview.
pub const ENV_EXECUTABLE: &str = "GOAT2_BROWSER_HELPER_EXECUTABLE";
/// Root of GOAT's `chrome-headless-shell` cache (`<root>/<platform>/<version>/<binary>`).
pub const ENV_CACHE_DIR: &str = "GOAT2_CHROME_HEADLESS_SHELL_DIR";
/// `0` (or `false`, `off`, `no`) turns off the one-time `chrome-headless-shell` download for hermetic tests and
/// offline hosts; the browser helper and html.preview then only use a browser that is already there.
pub const ENV_AUTO_INSTALL: &str = "GOAT2_BROWSER_AUTO_INSTALL";
/// The Chrome for Testing release html.preview installs.
pub const PINNED_VERSION: &str = "157.0.8103.78";

/// Whether GOAT may download its pinned `chrome-headless-shell`, given the `GOAT2_BROWSER_AUTO_INSTALL` value.
pub fn auto_install_allowed(value: Option<&OsStr>) -> bool {
    let Some(value) = value.and_then(OsStr::to_str) else {
        return true;
    };
    !matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "0" | "false" | "off" | "no"
    )
}

/// [auto_install_allowed] for this process's environment.
pub fn auto_install_enabled() -> bool {
    auto_install_allowed(std::env::var_os(ENV_AUTO_INSTALL).as_deref())
}

/// A Chrome for Testing platform folder and the shell binary inside each version folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShellPlatform {
    pub key: &'static str,
    pub binary: &'static str,
}

/// Platform folder for `std::env::consts` style `os` and `arch` values.
pub fn shell_platform(os: &str, arch: &str) -> Option<ShellPlatform> {
    let (key, binary) = match (os, arch) {
        ("linux", "x86_64") => ("linux64", "chrome-headless-shell"),
        ("linux", "aarch64") => ("linux-arm64", "chrome-headless-shell"),
        ("macos", "aarch64") => ("mac-arm64", "chrome-headless-shell"),
        ("macos", "x86_64") => ("mac-x64", "chrome-headless-shell"),
        ("windows", "x86") => ("win32", "chrome-headless-shell.exe"),
        ("windows", "x86_64" | "aarch64") => ("win64", "chrome-headless-shell.exe"),
        _ => return None,
    };
    Some(ShellPlatform { key, binary })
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

/// The newest cached shell under `root` (the pinned version first), refusing symlinked folders or binaries
/// and anything whose real path leaves `root`. A cached shell is one GOAT unpacked after its size and SHA-256
/// check; this lookup does not hash it again.
pub fn cached_shell(root: &Path, platform: ShellPlatform) -> Option<PathBuf> {
    if !is_plain_dir(root) {
        return None;
    }
    let real_root = std::fs::canonicalize(root).ok()?;
    let platform_dir = root.join(platform.key);
    if !is_plain_dir(&platform_dir) {
        return None;
    }
    let mut versions: Vec<String> = std::fs::read_dir(&platform_dir)
        .ok()?
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !name.is_empty() && !name.starts_with('.'))
        .collect();
    versions.sort_by(|a, b| {
        (b == PINNED_VERSION)
            .cmp(&(a == PINNED_VERSION))
            .then_with(|| compare_versions_desc(a, b))
    });
    versions.into_iter().find_map(|version| {
        let version_dir = platform_dir.join(&version);
        let candidate = version_dir.join(platform.binary);
        (is_plain_dir(&version_dir)
            && is_plain_executable(&candidate)
            && std::fs::canonicalize(&candidate).is_ok_and(|real| real.starts_with(&real_root)))
        .then_some(candidate)
    })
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
        key: "linux64",
        binary: "chrome-headless-shell",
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
        assert!(auto_install_allowed(None));
        assert!(auto_install_allowed(Some(OsStr::new("1"))));
        assert!(auto_install_allowed(Some(OsStr::new(""))));
        for off in ["0", "false", " OFF ", "No"] {
            assert!(!auto_install_allowed(Some(OsStr::new(off))), "{off}");
        }
        assert_eq!(shell_platform("linux", "x86_64").unwrap(), LINUX);
        assert_eq!(shell_platform("macos", "aarch64").unwrap().key, "mac-arm64");
        assert_eq!(shell_platform("windows", "aarch64").unwrap().key, "win64");
        assert_eq!(
            shell_platform("windows", "x86").unwrap().binary,
            "chrome-headless-shell.exe"
        );
        assert!(shell_platform("linux", "x86").is_none());
        assert!(shell_platform("freebsd", "x86_64").is_none());
    }

    #[test]
    fn cache_roots_put_the_override_first_and_drop_duplicates() {
        // A leading slash alone is drive-relative on Windows.
        let root = std::env::current_dir().unwrap();
        let data = root.join("data");
        let data = data.as_path();
        let default = data.join("tools/chrome-headless-shell");
        let shared = root.join("shared/shell");
        assert_eq!(cache_roots(data, None), vec![default.clone()]);
        assert_eq!(
            cache_roots(data, Some(OsStr::new(""))),
            vec![default.clone()]
        );
        assert_eq!(
            cache_roots(data, Some(shared.as_os_str())),
            vec![shared, default.clone()]
        );
        assert_eq!(cache_roots(data, Some(default.as_os_str())), vec![default]);
        let relative = cache_roots(data, Some(OsStr::new("rel/shell")));
        assert!(relative[0].is_absolute() && relative[0].ends_with("rel/shell"));
    }

    #[test]
    fn versions_sort_numerically_highest_first_like_the_helper() {
        // Text segments compare as text, descending ("beta" > "9"), as in browserDiscovery.ts.
        let mut names = vec!["9.0.1", "157.0.8103.78", "10.0.0", "beta", "157.0.8103.9"];
        names.sort_by(|a, b| compare_versions_desc(a, b));
        assert_eq!(
            names,
            ["beta", "157.0.8103.78", "157.0.8103.9", "10.0.0", "9.0.1"]
        );
    }

    #[cfg(unix)]
    fn shell(root: &Path, version: &str, mode: u32) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let dir = root.join(LINUX.key).join(version);
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join(LINUX.binary);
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
    }

    #[cfg(unix)]
    #[test]
    fn cached_shell_refuses_links_dot_folders_and_non_executables() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("cache");
        shell(&root, "200.0.0.0", 0o644);
        shell(&root, ".install-1", 0o755);
        let outside = shell(&tmp.path().join("outside"), "1.0.0.0", 0o755);
        let linked_bin_dir = root.join(LINUX.key).join("300.0.0.0");
        std::fs::create_dir_all(&linked_bin_dir).unwrap();
        std::os::unix::fs::symlink(&outside, linked_bin_dir.join(LINUX.binary)).unwrap();
        std::os::unix::fs::symlink(
            outside.parent().unwrap(),
            root.join(LINUX.key).join("400.0.0.0"),
        )
        .unwrap();
        assert_eq!(cached_shell(&root, LINUX), None);

        let linked_root = tmp.path().join("linked-root");
        std::os::unix::fs::symlink(tmp.path().join("outside"), &linked_root).unwrap();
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
        let mac = system_candidates("macos", &env_of(&[]));
        assert_eq!(
            mac,
            MACOS_BROWSERS.iter().map(PathBuf::from).collect::<Vec<_>>()
        );
        assert!(system_candidates("freebsd", &env_of(&[])).is_empty());
    }

    #[test]
    fn browser_candidate_lists_are_unique_and_cover_supported_systems() {
        use std::collections::HashSet;

        for paths in [
            LINUX_BROWSERS,
            MACOS_BROWSERS,
            UNIX_PATH_NAMES,
            WINDOWS_PATH_NAMES,
        ] {
            assert!(!paths.is_empty());
            assert_eq!(paths.iter().collect::<HashSet<_>>().len(), paths.len());
        }
        assert_eq!(
            WINDOWS_BROWSERS.iter().collect::<HashSet<_>>().len(),
            WINDOWS_BROWSERS.len()
        );
        assert_eq!(
            WINDOWS_ROOTS.iter().collect::<HashSet<_>>().len(),
            WINDOWS_ROOTS.len()
        );
        assert_eq!(LINUX_BROWSERS[0], "/usr/bin/google-chrome-stable");
        assert_eq!(
            MACOS_BROWSERS[0],
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
        );
        assert_eq!(
            WINDOWS_BROWSERS[0],
            &["Google", "Chrome", "Application", "chrome.exe"]
        );
        assert_eq!(UNIX_PATH_NAMES[0], "google-chrome");
        assert_eq!(WINDOWS_PATH_NAMES[0], "chrome.exe");
        for os in ["linux", "macos", "windows"] {
            let candidates = system_candidates(os, &env_of(&[("PROGRAMFILES", "/programs")]));
            assert!(!candidates.is_empty(), "{os}");
            assert_eq!(
                candidates.iter().collect::<HashSet<_>>().len(),
                candidates.len(),
                "{os}"
            );
        }
    }
}
