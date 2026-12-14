//! Zero-TCC-prompt desktop application & visible window inventory for the composer `@` picker
//! (PRD `G37` + `D-2026-12-01-Q`).
//!
//! Hard invariants:
//! - Calling [list_desktop_apps] MUST NEVER trigger a macOS Accessibility or Screen Recording
//!   TCC prompt.
//! - On macOS, Screen Recording readiness is read strictly via `CGPreflightScreenCaptureAccess()`
//!   (never `CGRequestScreenCaptureAccess`) and Accessibility via `AXIsProcessTrusted()` (never
//!   `AXIsProcessTrustedWithOptions` with prompt=true). Visible window titles are queried via
//!   `CGWindowListCopyWindowInfo` ONLY when `CGPreflightScreenCaptureAccess()` is already `true`.
//! - Installed apps combine macOS Spotlight (`mdfind` + single batched `mdls -plist -` for
//!   `kMDItemLastUsedDate_Ranking`, `kMDItemUseCount`, localized `kMDItemDisplayName`, English
//!   `kMDItemFSName`, `kMDItemCFBundleIdentifier`) with a bounded filesystem fallback scan of
//!   `/Applications`, `~/Applications`, and `/System/Applications` (depth <= 2), cached for 30 s.
//! - Running GUI apps (`type="Foreground"`) and frontmost state come from `/usr/bin/lsappinfo list`
//!   (LaunchServices read-only lookup; never prints process argv or environment).
//! - Excluded apps (GOAT itself, GOAT's Computer Use helper / CUAService, credential stores,
//!   System Settings) are strictly filtered out via [super::approvals::is_excluded] and
//!   [is_excluded_desktop_app].
//! - Windows (`start_menu`, `win_windows`) lists Start Menu shortcuts to an `.exe` and the
//!   processes behind visible top-level windows, with titles and the foreground app; Linux
//!   (`xdg`) lists XDG desktop entries and marks the ones this user's processes run. Their IDs
//!   are the ones goat-cu's driver launches on that OS (`.exe` path, desktop file id). Neither
//!   OS has a permission prompt this could raise.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use goat2_contracts::{
    ComputerUsePlatform, DesktopAppEntry, DesktopAppWindow, DesktopAppsListing,
    DesktopAppsUnavailableReason, MAX_DESKTOP_APP_ALIASES, MAX_DESKTOP_APP_LABEL_UTF16,
    MAX_DESKTOP_APP_PATH_UTF16, MAX_DESKTOP_APP_WINDOWS, MAX_DESKTOP_APPS, NativeAppIconRef,
    ThreadId, is_ecmascript_whitespace,
};

use super::approvals::is_excluded;
use super::manifest::app_key;

#[cfg(any(windows, test))]
mod start_menu;
#[cfg(any(windows, test))]
mod win_windows;
// XDG paths are POSIX paths: the module and its tests build only where those hold.
#[cfg(any(target_os = "linux", all(test, unix)))]
mod xdg;

/// Cache TTL for Spotlight + `/Applications` installed-app scans.
pub const INSTALLED_APPS_CACHE_TTL: Duration = Duration::from_secs(30);
/// Maximum bytes read from any single `Info.plist` file during fallback filesystem scans.
const MAX_INFO_PLIST_BYTES: usize = 256 * 1024;
/// Maximum directory entries inspected per applications folder during fallback scans.
const MAX_DIR_ENTRIES: usize = 500;
/// Maximum installed app paths passed to a single batched `mdls -plist -` call.
#[cfg(target_os = "macos")]
const MAX_MDLS_BATCH: usize = 300;

/// True on platforms where this host serves `list_desktop_apps` (`host_status.desktopApps`).
pub fn serves() -> bool {
    cfg!(any(
        target_os = "macos",
        target_os = "windows",
        target_os = "linux"
    ))
}

/// Current host platform enum for [DesktopAppsListing::platform].
pub fn current_platform() -> ComputerUsePlatform {
    #[cfg(target_os = "macos")]
    {
        ComputerUsePlatform::Macos
    }
    #[cfg(target_os = "windows")]
    {
        ComputerUsePlatform::Windows
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        ComputerUsePlatform::Linux
    }
}

/// Snapshot of zero-prompt desktop discovery inputs (injectable by tests so tests never depend on
/// the live desktop or trigger any OS permission check).
#[derive(Debug, Clone, Default)]
pub struct DesktopAppsSnapshot {
    pub running: Vec<RunningAppInfo>,
    pub installed: Vec<InstalledAppInfo>,
    pub windows_by_pid: HashMap<u32, Vec<DesktopAppWindow>>,
    /// Whether window titles may be listed: macOS answers `CGPreflightScreenCaptureAccess`;
    /// Windows reads titles without any grant (true); Linux reads none (false).
    pub screen_recording_granted: bool,
    /// macOS `AXIsProcessTrusted`; unused on Windows and Linux, which have no such grant.
    pub accessibility_granted: bool,
}

/// Pluggable discovery port for [list_desktop_apps] (production uses zero-TCC macOS queries;
/// tests inject deterministic snapshots).
pub trait DesktopAppsProvider: Send + Sync {
    fn snapshot(&self, home_dir: Option<&Path>) -> DesktopAppsSnapshot;

    /// Distinguish a failed helper exchange from a valid reply denying access.
    fn helper_available(&self) -> bool {
        true
    }
}

/// Running foreground GUI app discovered without TCC prompts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningAppInfo {
    pub name: String,
    pub bundle_id: Option<String>,
    pub path: Option<String>,
    pub pid: Option<u32>,
    pub frontmost: bool,
}

/// Installed desktop application discovered via Spotlight (`mdfind` + `mdls`) or folder scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledAppInfo {
    pub name: String,
    pub bundle_id: Option<String>,
    pub path: String,
    pub aliases: Vec<String>,
    pub last_used_at: Option<String>,
    pub use_count: Option<u64>,
}

/// Context passed by the host command handler when answering `list_desktop_apps`.
#[derive(Debug, Clone)]
pub struct ListDesktopAppsContext<'a> {
    pub thread_id: Option<ThreadId>,
    pub always_allowed_apps: &'a [String],
    pub computer_use_enabled: bool,
    pub computer_use_disabled_by_setting: bool,
    pub has_app_engine: bool,
    pub home_dir: Option<&'a Path>,
}

/// Computes the typed `unavailableReason` for a [DesktopAppsListing] without prompting.
pub fn resolve_unavailable_reason(
    platform: &ComputerUsePlatform,
    computer_use_disabled_by_setting: bool,
    has_app_engine: bool,
    screen_recording_granted: bool,
    accessibility_granted: bool,
) -> Option<DesktopAppsUnavailableReason> {
    if computer_use_disabled_by_setting {
        return Some(DesktopAppsUnavailableReason::ComputerUseDisabled);
    }
    if !has_app_engine {
        return Some(DesktopAppsUnavailableReason::HelperUnavailable);
    }
    // Only macOS has grants (Screen Recording, Accessibility) the listing reads without a
    // prompt. Windows and Linux session readiness (secure desktop, display, D-Bus) is answered
    // by computer use status, where it has its own next step.
    if *platform == ComputerUsePlatform::Macos
        && (!screen_recording_granted || !accessibility_granted)
    {
        return Some(DesktopAppsUnavailableReason::PermissionsNeeded);
    }
    None
}

/// Collects and merges running apps, visible window titles (only when already permitted), and
/// installed apps using either `provider` (for tests) or the live zero-TCC macOS implementation.
pub fn list_desktop_apps(
    ctx: &ListDesktopAppsContext<'_>,
    provider: Option<&dyn DesktopAppsProvider>,
) -> DesktopAppsListing {
    let snapshot = match provider {
        Some(p) => p.snapshot(ctx.home_dir),
        None => collect_live_snapshot(ctx.home_dir),
    };
    let platform = current_platform();
    let available = provider.is_none_or(DesktopAppsProvider::helper_available);
    let titles = available
        && snapshot.screen_recording_granted
        && !(platform == ComputerUsePlatform::Macos && ctx.computer_use_disabled_by_setting);
    let unavailable_reason = resolve_unavailable_reason(
        &platform,
        ctx.computer_use_disabled_by_setting,
        ctx.has_app_engine && available,
        titles,
        snapshot.accessibility_granted,
    );
    let apps = merge_desktop_apps(
        &snapshot.running,
        &snapshot.installed,
        &snapshot.windows_by_pid,
        titles,
        ctx.always_allowed_apps,
    );
    DesktopAppsListing {
        platform,
        computer_use_enabled: ctx.computer_use_enabled,
        window_titles_available: titles,
        unavailable_reason,
        thread_id: ctx.thread_id.clone(),
        apps,
    }
}

/// True when an app should never be returned as a controllable target (GOAT itself, GOAT's
/// Computer Use helper / CUAService, credential stores, System Settings, cua-driver).
pub fn is_excluded_desktop_app(
    id: &str,
    name: &str,
    bundle_id: Option<&str>,
    path: Option<&str>,
) -> bool {
    let check_token = |raw: &str| {
        let lower = raw.trim().to_ascii_lowercase();
        if lower.is_empty() {
            return false;
        }
        is_excluded(raw)
            || lower.contains("cuaservice")
            || lower.contains("cua-helper")
            || lower.contains("cua_helper")
            || lower.starts_with("si.goat.")
            || lower.ends_with(".computer-use")
            || lower == "goat computer use"
            || lower == "goat 2"
            || lower == "goat 2 (dev)"
            || lower == "goat"
    };
    check_token(id)
        || check_token(name)
        || bundle_id.is_some_and(check_token)
        || path.is_some_and(|p| {
            let lower = p.to_ascii_lowercase();
            lower.contains("cuaservice")
                || lower.ends_with("/goat 2.app")
                || lower.ends_with("/goat 2 (dev).app")
                || lower.ends_with("/goat computer use.app")
                || lower.ends_with("/goat.app")
        })
}

/// Merges running apps, installed apps, visible windows, and per-thread `alwaysAllowed` flags into
/// a deduplicated, bounded, deterministically ranked list for the `@` picker.
pub fn merge_desktop_apps(
    running: &[RunningAppInfo],
    installed: &[InstalledAppInfo],
    windows_by_pid: &HashMap<u32, Vec<DesktopAppWindow>>,
    window_titles_available: bool,
    always_allowed_apps: &[String],
) -> Vec<DesktopAppEntry> {
    let allowed_keys: HashSet<String> = always_allowed_apps
        .iter()
        .map(|a| app_key(a))
        .filter(|k| !k.is_empty())
        .collect();

    struct Acc {
        id: String,
        name: String,
        bundle_id: Option<String>,
        path: Option<String>,
        aliases: Vec<String>,
        running: bool,
        frontmost: bool,
        installed: bool,
        pid: Option<u32>,
        last_used_at: Option<String>,
        use_count: Option<u64>,
        windows: Vec<DesktopAppWindow>,
    }

    let mut by_key: BTreeMap<String, Acc> = BTreeMap::new();
    let mut name_to_key: HashMap<String, String> = HashMap::new();

    // 1. Seed installed apps (carrying Spotlight lastUsedAt, useCount, and localized aliases).
    for app in installed {
        let Some(name) = sanitize_label(&app.name) else {
            continue;
        };
        let bundle_id = app.bundle_id.as_deref().and_then(sanitize_label);
        let id = bundle_id.clone().unwrap_or_else(|| name.clone());
        let path = sanitize_path(&app.path);
        if is_excluded_desktop_app(&id, &name, bundle_id.as_deref(), path.as_deref()) {
            continue;
        }
        let key = app_key(&id);
        if key.is_empty() {
            continue;
        }
        let mut aliases = Vec::new();
        push_alias(&mut aliases, &name);
        for alias in &app.aliases {
            push_alias(&mut aliases, alias);
        }
        if let Some(ref bid) = bundle_id {
            push_alias(&mut aliases, bid);
        }
        let last_used_at = app
            .last_used_at
            .as_deref()
            .filter(|s| goat2_contracts::serde_util::is_rfc3339(s))
            .map(str::to_owned);
        let use_count = app
            .use_count
            .filter(|&c| c <= goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER);

        match by_key.get_mut(&key) {
            Some(existing) => {
                existing.installed = true;
                for alias in aliases {
                    push_alias(&mut existing.aliases, &alias);
                }
                if existing.path.is_none() {
                    existing.path = path;
                }
                if existing.last_used_at.as_deref() < last_used_at.as_deref() {
                    existing.last_used_at = last_used_at;
                }
                if existing.use_count.unwrap_or(0) < use_count.unwrap_or(0) {
                    existing.use_count = use_count;
                }
            }
            None => {
                name_to_key
                    .entry(app_key(&name))
                    .or_insert_with(|| key.clone());
                for alias in &aliases {
                    name_to_key
                        .entry(app_key(alias))
                        .or_insert_with(|| key.clone());
                }
                by_key.insert(
                    key,
                    Acc {
                        id,
                        name,
                        bundle_id,
                        path,
                        aliases,
                        running: false,
                        frontmost: false,
                        installed: true,
                        pid: None,
                        last_used_at,
                        use_count,
                        windows: Vec::new(),
                    },
                );
            }
        }
    }

    // 2. Merge running foreground GUI apps + visible windows (only when Screen Recording granted).
    for app in running {
        let Some(name) = sanitize_label(&app.name) else {
            continue;
        };
        let bundle_id = app.bundle_id.as_deref().and_then(sanitize_label);
        let id = bundle_id.clone().unwrap_or_else(|| name.clone());
        let path = app.path.as_deref().and_then(sanitize_path);
        if is_excluded_desktop_app(&id, &name, bundle_id.as_deref(), path.as_deref()) {
            continue;
        }
        let primary_key = app_key(&id);
        let lookup_key = if by_key.contains_key(&primary_key) {
            primary_key
        } else if let Some(mapped) = name_to_key.get(&app_key(&name)) {
            mapped.clone()
        } else {
            primary_key
        };
        if lookup_key.is_empty() {
            continue;
        }

        let windows: Vec<DesktopAppWindow> = if window_titles_available {
            app.pid
                .and_then(|pid| windows_by_pid.get(&pid))
                .map(|list| {
                    let mut seen_wids = HashSet::new();
                    list.iter()
                        .filter_map(|w| {
                            if w.window_id > goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER {
                                return None;
                            }
                            let title = sanitize_label(&w.title)?;
                            if !seen_wids.insert(w.window_id) {
                                return None;
                            }
                            Some(DesktopAppWindow {
                                window_id: w.window_id,
                                title,
                            })
                        })
                        .take(MAX_DESKTOP_APP_WINDOWS)
                        .collect()
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        match by_key.get_mut(&lookup_key) {
            Some(existing) => {
                existing.running = true;
                existing.frontmost |= app.frontmost;
                if existing.pid.is_none() || app.frontmost {
                    existing.pid = app.pid;
                }
                if existing.path.is_none() {
                    existing.path = path;
                }
                if existing.bundle_id.is_none() {
                    existing.bundle_id = bundle_id.clone();
                }
                push_alias(&mut existing.aliases, &name);
                if let Some(ref bid) = bundle_id {
                    push_alias(&mut existing.aliases, bid);
                }
                for w in windows {
                    if existing.windows.len() >= MAX_DESKTOP_APP_WINDOWS {
                        break;
                    }
                    if !existing.windows.iter().any(|e| e.window_id == w.window_id) {
                        existing.windows.push(w);
                    }
                }
            }
            None => {
                let mut aliases = Vec::new();
                push_alias(&mut aliases, &name);
                if let Some(ref bid) = bundle_id {
                    push_alias(&mut aliases, bid);
                }
                if let Some(fs_name) = path.as_deref().and_then(app_stem_from_path) {
                    push_alias(&mut aliases, &fs_name);
                }
                by_key.insert(
                    lookup_key,
                    Acc {
                        id,
                        name,
                        bundle_id,
                        path,
                        aliases,
                        running: true,
                        frontmost: app.frontmost,
                        installed: false,
                        pid: app.pid,
                        last_used_at: None,
                        use_count: None,
                        windows,
                    },
                );
            }
        }
    }

    let mut entries: Vec<DesktopAppEntry> = by_key
        .into_values()
        .map(|acc| {
            let always_allowed = allowed_keys.contains(&app_key(&acc.id))
                || acc
                    .bundle_id
                    .as_deref()
                    .is_some_and(|b| allowed_keys.contains(&app_key(b)))
                || allowed_keys.contains(&app_key(&acc.name));
            DesktopAppEntry {
                id: acc.id,
                name: acc.name,
                bundle_id: acc.bundle_id,
                path: acc.path,
                icon_url: None,
                aliases: acc.aliases,
                running: acc.running,
                frontmost: acc.frontmost,
                installed: acc.installed,
                always_allowed,
                pid: acc.pid,
                last_used_at: acc.last_used_at,
                use_count: acc.use_count,
                windows: acc.windows,
            }
        })
        .collect();

    // Deterministic day-1 ranking:
    // 1. Frontmost running app first
    // 2. Other running apps before installed-only apps
    // 3. Most recently used (Spotlight lastUsedAt desc)
    // 4. Highest Spotlight useCount desc
    // 5. Case-insensitive display name asc, then id asc
    entries.sort_by(|a, b| {
        b.frontmost
            .cmp(&a.frontmost)
            .then_with(|| b.running.cmp(&a.running))
            .then_with(|| b.last_used_at.cmp(&a.last_used_at))
            .then_with(|| b.use_count.unwrap_or(0).cmp(&a.use_count.unwrap_or(0)))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
    entries.truncate(MAX_DESKTOP_APPS);
    entries
}

#[cfg(target_os = "macos")]
mod helper_windows;
#[cfg(target_os = "macos")]
pub use helper_windows::packaged_provider;

mod icons;
mod live;
mod parsing;

use icons::*;
pub use icons::{enrich_desktop_app_icons, enrich_screen_target_app_icons, find_app_bundle_path};
use live::collect_live_snapshot;
pub use parsing::{
    PlistAppMeta, parse_info_plist_xml, parse_lsappinfo_list, parse_mdls_plist,
    scan_applications_dirs,
};

#[cfg(test)]
mod tests;
