use std::path::{Path, PathBuf};

pub use super::super::android_env::{
    AndroidSdkDiscovery, AndroidSdkInfo, AndroidTool, android_avds_available,
    device_host_env_overrides_os, discover_android_sdk, find_android_java_home, find_android_sdk,
};
use super::super::{DevicePlatform, DevicePlatformAvailability};

/// Search `PATH` (and standard macOS prefixes) for an executable command.
#[cfg(not(windows))]
pub fn find_command_on_path(name: &str) -> Option<PathBuf> {
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in goat2_engine_api::path_env::split_paths(&path_var) {
            let candidate = dir.join(name);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        for fallback_dir in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"] {
            let candidate = Path::new(fallback_dir).join(name);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// Search `PATH` for a command the way Windows' shell would, minus its risks: only absolute PATH
/// entries count (a `.` entry or a relative one would let the host's working folder, a cloned
/// checkout, supply `node.exe`), and the name takes PATHEXT's extensions in order, never the bare
/// name (npm's extensionless `npm` is a `sh` script) (docs/design/windows-landmine-audit.md WA-2).
#[cfg(windows)]
pub fn find_command_on_path(name: &str) -> Option<PathBuf> {
    windows_command_on_path(
        name,
        std::env::var_os("PATH").as_deref(),
        std::env::var_os("PATHEXT").as_deref(),
        &|path: &Path| is_executable_file(path),
    )
}

/// The Windows lookup of [find_command_on_path] with PATH, PATHEXT and the file test as inputs, so
/// it is tested on every platform. Only what std can start is a candidate (`.com`, `.exe`, and
/// `.bat`/`.cmd` through cmd.exe), in PATHEXT's order: a `.ps1` PATHEXT lists first would fail to
/// spawn while npm's `npm.cmd` sits beside it. Each extension is tried lower- then upper-case (a
/// folder can be case-sensitive), and PATH entries may be quoted and hold `;`.
#[cfg(any(windows, test))]
pub(super) fn windows_command_on_path(
    name: &str,
    path: Option<&std::ffi::OsStr>,
    pathext: Option<&std::ffi::OsStr>,
    is_file: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let pathext = pathext
        .map(|v| v.to_string_lossy().into_owned())
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".to_owned());
    let extensions: Vec<String> = pathext
        .split(';')
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .filter(|ext| matches!(ext.as_str(), ".com" | ".exe" | ".bat" | ".cmd"))
        .collect();
    let named_ext = name
        .rsplit_once('.')
        .map(|(_, ext)| format!(".{}", ext.to_ascii_lowercase()));
    let candidates: Vec<String> = match named_ext {
        Some(ext) if extensions.contains(&ext) => vec![name.to_owned()],
        _ => extensions
            .iter()
            .flat_map(|ext| {
                [
                    format!("{name}{ext}"),
                    format!("{name}{}", ext.to_ascii_uppercase()),
                ]
            })
            .collect(),
    };
    let path = path?.to_string_lossy().into_owned();
    for entry in goat2_engine_api::path_env::split_windows(&path) {
        let dir = entry.trim();
        let bytes = dir.as_bytes();
        let drive_absolute = bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'\\' | b'/');
        if !drive_absolute && !dir.starts_with("\\\\") {
            continue;
        }
        let sep = if dir.ends_with(['\\', '/']) { "" } else { "\\" };
        for candidate in &candidates {
            let hit = PathBuf::from(format!("{dir}{sep}{candidate}"));
            if is_file(&hit) {
                return Some(hit);
            }
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

pub fn is_command_available(name: &str) -> bool {
    find_command_on_path(name).is_some()
}

pub fn resolve_node_executable() -> Option<PathBuf> {
    find_command_on_path("node")
}

pub fn find_android_sdk_root() -> Option<PathBuf> {
    find_android_sdk().map(|s| s.root)
}

pub(crate) fn android_platform_availability_from(
    discovery: &AndroidSdkDiscovery,
) -> DevicePlatformAvailability {
    let available = discovery.sdk.is_some();
    DevicePlatformAvailability {
        platform: DevicePlatform::Android,
        available,
        reason: (!available).then(|| discovery.missing_tool_message(AndroidTool::Adb)),
    }
}
