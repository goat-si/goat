//! Locating Node, the helper entry, packaged Electron runtimes and installed browser binaries.

use super::*;

pub(super) fn resolve_node_program(
    override_node: Option<&OsStr>,
    path_var: Option<&OsStr>,
) -> Option<PathBuf> {
    if let Some(val) = override_node.filter(|v| !v.is_empty()) {
        let path = PathBuf::from(val);
        if is_windows_batch_file(&path) {
            // std runs .cmd/.bat through cmd.exe; the helper is always started as node.exe itself.
            return None;
        }
        if path.is_absolute() || path.components().count() > 1 {
            return path.is_file().then_some(path);
        }
        return resolve_program_in_path(val, path_var);
    }
    resolve_node_in_path(path_var)
}

/// `true` for a `.cmd` or `.bat` file on Windows, which only cmd.exe can start.
pub(super) fn is_windows_batch_file(path: &Path) -> bool {
    cfg!(windows)
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
}

/// A bare program name in PATH. On Windows a name without an extension is looked up as
/// `<name>.exe` (what a shell would run), never as a `.cmd` shim.
pub(super) fn resolve_program_in_path(
    program: &OsStr,
    path_var: Option<&OsStr>,
) -> Option<PathBuf> {
    if cfg!(windows) && Path::new(program).extension().is_none() {
        let mut exe = program.to_os_string();
        exe.push(".exe");
        if let Some(found) = resolve_in_path(&exe, path_var) {
            return Some(found);
        }
    }
    resolve_in_path(program, path_var)
}

pub(super) fn resolve_node_in_path(path_var: Option<&OsStr>) -> Option<PathBuf> {
    // On Windows only node.exe: a node.cmd shim would run through cmd.exe.
    resolve_in_path(
        OsStr::new(if cfg!(windows) { "node.exe" } else { "node" }),
        path_var,
    )
}

pub(super) fn resolve_in_path(program: &OsStr, path_var: Option<&OsStr>) -> Option<PathBuf> {
    let path_var = path_var?;
    for dir in goat2_engine_api::path_env::executable_folders(path_var) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(program);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

pub(super) fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        (meta.permissions().mode() & 0o111) != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

pub(super) fn find_candidate_entry(current_exe: Option<&Path>) -> Option<PathBuf> {
    let exe_dir = current_exe.and_then(Path::parent)?;
    let packaged = [
        // Standalone binary sitting beside browser-helper/.
        exe_dir.join("browser-helper").join("dist").join("main.js"),
        // macOS app bundle: Contents/Resources/bin/goat2-host -> Contents/Resources/browser-helper/dist/main.js
        exe_dir
            .join("..")
            .join("browser-helper")
            .join("dist")
            .join("main.js"),
        // Alternative macOS layout: Contents/MacOS/goat2-host -> Contents/Resources/browser-helper/dist/main.js
        exe_dir
            .join("..")
            .join("Resources")
            .join("browser-helper")
            .join("dist")
            .join("main.js"),
        // Linux/Windows layout: <app>/bin/goat2-host -> <app>/resources/browser-helper/dist/main.js
        exe_dir
            .join("..")
            .join("resources")
            .join("browser-helper")
            .join("dist")
            .join("main.js"),
    ];
    for candidate in packaged {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    search_ancestors_for_entry(exe_dir)
}

/// Returns the enclosing macOS `.app/Contents` directory when `current_exe` is
/// `<App>.app/Contents/Resources/bin/<exe>` or `<App>.app/Contents/MacOS/<exe>`.
pub(super) fn macos_bundle_contents_dir(current_exe: Option<&Path>) -> Option<PathBuf> {
    let exe_dir = current_exe.and_then(Path::parent)?;
    if exe_dir.file_name() == Some(OsStr::new("bin")) {
        let resources = exe_dir.parent()?;
        if resources.file_name() == Some(OsStr::new("Resources")) {
            let contents = resources.parent()?;
            if contents.file_name() == Some(OsStr::new("Contents")) {
                return Some(contents.to_path_buf());
            }
        }
    } else if exe_dir.file_name() == Some(OsStr::new("MacOS")) {
        let contents = exe_dir.parent()?;
        if contents.file_name() == Some(OsStr::new("Contents")) {
            return Some(contents.to_path_buf());
        }
    }
    None
}

pub(super) fn is_packaged_app_entry(current_exe: Option<&Path>, entry: &Path) -> bool {
    let Some(contents) = macos_bundle_contents_dir(current_exe) else {
        return false;
    };
    let expected = contents
        .join("Resources")
        .join("browser-helper")
        .join("dist")
        .join("main.js");
    if let (Ok(a), Ok(b)) = (
        std::fs::canonicalize(entry),
        std::fs::canonicalize(&expected),
    ) {
        a == b
    } else {
        entry == expected
    }
}

/// Extracts `CFBundleExecutable` from an XML macOS `Info.plist` without invoking external tools.
pub(super) fn parse_cf_bundle_executable(plist_xml: &str) -> Option<String> {
    let key_tag = "<key>CFBundleExecutable</key>";
    let after_key = plist_xml.split_once(key_tag)?.1;
    let after_open = after_key.split_once("<string>")?.1;
    let value = after_open.split_once("</string>")?.0.trim();
    if value.is_empty()
        || value == "."
        || value == ".."
        || value.contains('/')
        || value.contains('\\')
        || value.contains('\0')
    {
        return None;
    }
    Some(value.to_owned())
}

/// Discovers the enclosing macOS app's Electron binary (`Contents/MacOS/<CFBundleExecutable>`)
/// so a standalone packaged `goat2-host` can run `browser-helper` with `ELECTRON_RUN_AS_NODE=1`
/// even when no system `node` is on `PATH`.
pub(super) fn resolve_packaged_electron_program(current_exe: Option<&Path>) -> Option<PathBuf> {
    let contents = macos_bundle_contents_dir(current_exe)?;
    let macos_dir = contents.join("MacOS");
    let plist_path = contents.join("Info.plist");
    if let Ok(plist_text) = std::fs::read_to_string(&plist_path)
        && let Some(exec_name) = parse_cf_bundle_executable(&plist_text)
    {
        let candidate = macos_dir.join(exec_name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    for known in ["GOAT 2 (Dev)", "GOAT 2 (Nightly)", "GOAT 2"] {
        let candidate = macos_dir.join(known);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

pub(super) fn search_ancestors_for_entry(start: &Path) -> Option<PathBuf> {
    for ancestor in start.ancestors().take(DISCOVERY_ANCESTOR_DEPTH) {
        let dist = ancestor
            .join("apps")
            .join("browser-helper")
            .join("dist")
            .join("main.js");
        if dist.is_file() {
            return Some(dist);
        }
        let src = ancestor
            .join("apps")
            .join("browser-helper")
            .join("src")
            .join("main.ts");
        if src.is_file() {
            return Some(src);
        }
    }
    None
}

pub(super) fn has_playwright_chromium_in_env() -> bool {
    playwright_chromium_in_env().is_some()
}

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

/// The shared system candidate list (fixed locations, then PATH), the one html.preview and the helper read.
pub(super) fn has_system_browser_binary() -> bool {
    goat2_host_kit::chromium::system_browser().is_some()
}

/// A cached shell in GOAT's cache root, by the shared scan (no symlinks, contained in the root, newest
/// version first), the folders the helper scans too.
pub(super) fn has_verified_chrome_headless_shell_in_dir(cache_root: &Path) -> bool {
    goat2_host_kit::chromium::current_shell_platform()
        .and_then(|platform| goat2_host_kit::chromium::cached_shell(cache_root, platform))
        .is_some()
}
