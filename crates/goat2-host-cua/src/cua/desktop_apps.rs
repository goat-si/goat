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
    let unavailable_reason = resolve_unavailable_reason(
        &platform,
        ctx.computer_use_disabled_by_setting,
        ctx.has_app_engine,
        snapshot.screen_recording_granted,
        snapshot.accessibility_granted,
    );
    let apps = merge_desktop_apps(
        &snapshot.running,
        &snapshot.installed,
        &snapshot.windows_by_pid,
        snapshot.screen_recording_granted,
        ctx.always_allowed_apps,
    );
    DesktopAppsListing {
        platform,
        computer_use_enabled: ctx.computer_use_enabled,
        window_titles_available: snapshot.screen_recording_granted,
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

/// Maximum number of uncached `.app` bundles resolved synchronously during one `list_desktop_apps`
/// call (cache hits attach unconditionally across all entries).
const MAX_EAGER_LIST_ICON_EXTRACTIONS: usize = 40;
/// Total wall-clock budget for eager pure-Rust icon extraction during one `list_desktop_apps` call.
const LIST_ICON_ENRICH_BUDGET: Duration = Duration::from_millis(150);

/// Attaches signed `/api/assets/{token}/native-app-icon.png` URLs onto discovered desktop app
/// entries without blocking or triggering OS permission prompts.
///
/// Cache hits attach immediately for all entries; uncached top-ranked entries are extracted in
/// pure Rust within a bounded wall-clock budget (never spawning subprocesses during listing).
pub fn enrich_desktop_app_icons(
    apps: &mut [DesktopAppEntry],
    assets: &crate::assets::AssetService,
) {
    let started = Instant::now();
    let mut extracted = 0usize;
    for app in apps.iter_mut() {
        let Some(ref path) = app.path else {
            continue;
        };
        // P1-1: skip any path outside zero-TCC allowed roots BEFORE touching the filesystem.
        if !assets.is_app_bundle_path_allowed(path) {
            continue;
        }
        // O(1) hot in-memory cache hits attach immediately across all entries.
        if let Some(url) = assets.mint_hot_cached_native_app_icon_for_bundle(path) {
            app.icon_url = Some(url.relative_url);
            continue;
        }
        // Cold disk probes and pure-Rust extractions both share the bounded wall-clock budget.
        if started.elapsed() >= LIST_ICON_ENRICH_BUDGET {
            continue;
        }
        if let Some(url) = assets.mint_cached_native_app_icon_for_bundle(path) {
            app.icon_url = Some(url.relative_url);
            continue;
        }
        if extracted < MAX_EAGER_LIST_ICON_EXTRACTIONS
            && started.elapsed() < LIST_ICON_ENRICH_BUDGET
        {
            extracted += 1;
            if let Ok(url) = assets.mint_native_app_icon_for_bundle(path, false) {
                app.icon_url = Some(url.relative_url);
            }
        }
    }
}

/// Enriches desktop `"app"` screen targets with bounded content-hash `icon_hash` references
/// backed by `<dataDir>/cache/surface-icons/<sha256>.png` (reusing the zero-TCC native app icon
/// extractor and disk cache so Web, Desktop, and Mobile display real app icons).
pub fn enrich_screen_target_app_icons(
    targets: &mut [goat2_contracts::ScreenTargetLabel],
    assets: &crate::assets::AssetService,
    home_dir: Option<&Path>,
) {
    for target in targets.iter_mut() {
        if target.kind != "app" || target.icon_hash.is_some() {
            continue;
        }
        let reference = target
            .bundle_id
            .as_deref()
            .filter(|b| !b.trim().is_empty())
            .map(|b| NativeAppIconRef::BundleId {
                bundle_id: b.to_owned(),
            })
            .unwrap_or_else(|| NativeAppIconRef::DisplayName {
                display_name: target.label.clone(),
            });
        let bundle_path = find_app_bundle_path(&reference, home_dir, None).or_else(|| {
            target.bundle_id.as_ref().and_then(|_| {
                find_app_bundle_path(
                    &NativeAppIconRef::DisplayName {
                        display_name: target.label.clone(),
                    },
                    home_dir,
                    None,
                )
            })
        });
        if let Some(path) = bundle_path
            && assets.is_app_bundle_path_allowed(&path)
            && let Some(hash) = assets.surface_icon_hash_for_bundle(&path, true)
        {
            target.icon_hash = Some(hash);
        }
    }
}

/// Resolves a [NativeAppIconRef] (`app-path`, `bundle-id`, `app-id`, or `display-name`) to a
/// candidate `.app` bundle path using zero-TCC cached discovery (never triggers OS prompts).
pub fn find_app_bundle_path(
    reference: &NativeAppIconRef,
    home_dir: Option<&Path>,
    provider: Option<&dyn DesktopAppsProvider>,
) -> Option<String> {
    match reference {
        NativeAppIconRef::AppPath { path } => Some(path.clone()),
        NativeAppIconRef::BundleId { bundle_id } => {
            find_bundle_path_by_identifier(bundle_id, home_dir, provider)
        }
        NativeAppIconRef::AppId { app_id } => {
            find_bundle_path_by_identifier(app_id, home_dir, provider)
        }
        NativeAppIconRef::DisplayName { display_name } => {
            find_bundle_path_by_display_name(display_name, home_dir, provider)
        }
    }
}

fn collect_snapshot_for_icons(
    home_dir: Option<&Path>,
    provider: Option<&dyn DesktopAppsProvider>,
) -> DesktopAppsSnapshot {
    match provider {
        Some(p) => p.snapshot(home_dir),
        None => collect_live_snapshot(home_dir),
    }
}

fn is_app_path_str(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("app"))
}

fn find_bundle_path_by_identifier(
    needle: &str,
    home_dir: Option<&Path>,
    provider: Option<&dyn DesktopAppsProvider>,
) -> Option<String> {
    let target = app_key(needle);
    if target.is_empty() {
        return None;
    }
    let snapshot = collect_snapshot_for_icons(home_dir, provider);

    // 1. Exact bundle_id match on running apps first, then installed apps.
    for app in &snapshot.running {
        if let Some(ref p) = app.path
            && is_app_path_str(p)
            && app
                .bundle_id
                .as_deref()
                .is_some_and(|b| app_key(b) == target)
        {
            return Some(p.clone());
        }
    }
    for app in &snapshot.installed {
        if is_app_path_str(&app.path)
            && app
                .bundle_id
                .as_deref()
                .is_some_and(|b| app_key(b) == target)
        {
            return Some(app.path.clone());
        }
    }
    // 2. Fallback to display name / alias / bundle stem match (e.g. when `appId` is a plain name).
    find_bundle_path_in_snapshot_by_name(&snapshot, &target)
}

fn find_bundle_path_by_display_name(
    needle: &str,
    home_dir: Option<&Path>,
    provider: Option<&dyn DesktopAppsProvider>,
) -> Option<String> {
    let target = app_key(needle);
    if target.is_empty() {
        return None;
    }
    let snapshot = collect_snapshot_for_icons(home_dir, provider);
    find_bundle_path_in_snapshot_by_name(&snapshot, &target)
}

fn find_bundle_path_in_snapshot_by_name(
    snapshot: &DesktopAppsSnapshot,
    target_key: &str,
) -> Option<String> {
    for app in &snapshot.running {
        if let Some(ref p) = app.path
            && is_app_path_str(p)
            && (app_key(&app.name) == target_key
                || app_stem_from_path(p).is_some_and(|s| app_key(&s) == target_key))
        {
            return Some(p.clone());
        }
    }
    for app in &snapshot.installed {
        if !is_app_path_str(&app.path) {
            continue;
        }
        if app_key(&app.name) == target_key
            || app.aliases.iter().any(|a| app_key(a) == target_key)
            || app_stem_from_path(&app.path).is_some_and(|s| app_key(&s) == target_key)
        {
            return Some(app.path.clone());
        }
    }
    None
}

fn push_alias(aliases: &mut Vec<String>, raw: &str) {
    if aliases.len() >= MAX_DESKTOP_APP_ALIASES {
        return;
    }
    let Some(clean) = sanitize_label(raw) else {
        return;
    };
    if !aliases
        .iter()
        .any(|existing| existing.eq_ignore_ascii_case(&clean))
    {
        aliases.push(clean);
    }
}

fn app_stem_from_path(path: &str) -> Option<String> {
    let p = Path::new(path);
    if p.extension().and_then(|e| e.to_str()) == Some("app") {
        p.file_stem()
            .and_then(|s| s.to_str())
            .and_then(sanitize_label)
    } else {
        None
    }
}

fn sanitize_label(raw: &str) -> Option<String> {
    let trimmed = raw.trim_matches(is_ecmascript_whitespace);
    if trimmed.is_empty() {
        return None;
    }
    let cleaned: String = trimmed
        .chars()
        .map(|c| {
            if c.is_control() || c == '\u{2028}' || c == '\u{2029}' {
                ' '
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches(is_ecmascript_whitespace);
    if trimmed.is_empty() {
        return None;
    }
    let truncated =
        truncate_utf16(trimmed, MAX_DESKTOP_APP_LABEL_UTF16).trim_matches(is_ecmascript_whitespace);
    (!truncated.is_empty()).then(|| truncated.to_owned())
}

fn sanitize_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}')
        || trimmed.encode_utf16().count() > MAX_DESKTOP_APP_PATH_UTF16
    {
        return None;
    }
    Some(trimmed.to_owned())
}

fn truncate_utf16(s: &str, max_units: usize) -> &str {
    let mut units = 0usize;
    for (idx, ch) in s.char_indices() {
        let w = ch.len_utf16();
        if units + w > max_units {
            return &s[..idx];
        }
        units += w;
    }
    s
}

/// Parses `/usr/bin/lsappinfo list` output into running foreground GUI apps.
///
/// Only entries with `type="Foreground"` are kept, excluding background daemons and `UIElement`
/// menu-bar agents. Header lines carrying `(in front)` mark the active/frontmost app.
pub fn parse_lsappinfo_list(stdout: &str) -> Vec<RunningAppInfo> {
    let mut apps = Vec::new();
    let mut cur_name: Option<String> = None;
    let mut cur_frontmost = false;
    let mut cur_bundle_id: Option<String> = None;
    let mut cur_bundle_path: Option<String> = None;
    let mut cur_pid: Option<u32> = None;
    let mut cur_foreground = false;

    let flush = |apps: &mut Vec<RunningAppInfo>,
                 name: &mut Option<String>,
                 frontmost: &mut bool,
                 bundle_id: &mut Option<String>,
                 bundle_path: &mut Option<String>,
                 pid: &mut Option<u32>,
                 foreground: &mut bool| {
        if *foreground && let Some(app_name) = name.take() {
            apps.push(RunningAppInfo {
                name: app_name,
                bundle_id: bundle_id.take(),
                path: bundle_path.take(),
                pid: pid.take(),
                frontmost: *frontmost,
            });
        } else {
            *name = None;
            *bundle_id = None;
            *bundle_path = None;
            *pid = None;
        }
        *frontmost = false;
        *foreground = false;
    };

    for line in stdout.lines() {
        let trimmed = line.trim();
        if let Some((name, in_front)) = parse_lsappinfo_header(trimmed) {
            flush(
                &mut apps,
                &mut cur_name,
                &mut cur_frontmost,
                &mut cur_bundle_id,
                &mut cur_bundle_path,
                &mut cur_pid,
                &mut cur_foreground,
            );
            cur_name = Some(name);
            cur_frontmost = in_front;
            continue;
        }
        if cur_name.is_none() {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("bundleID=") {
            if let Some(val) = parse_quoted_value(rest) {
                cur_bundle_id = Some(val);
            }
        } else if let Some(rest) = trimmed.strip_prefix("bundle path=") {
            if let Some(val) = parse_quoted_value(rest) {
                cur_bundle_path = Some(val);
            }
        } else if let Some(rest) = trimmed.strip_prefix("pid = ") {
            if let Some(num) = rest.split_whitespace().next()
                && let Ok(p) = num.parse::<u32>()
            {
                cur_pid = Some(p);
            }
            if rest.contains("type=\"Foreground\"") {
                cur_foreground = true;
            }
        }
    }
    flush(
        &mut apps,
        &mut cur_name,
        &mut cur_frontmost,
        &mut cur_bundle_id,
        &mut cur_bundle_path,
        &mut cur_pid,
        &mut cur_foreground,
    );
    apps
}

fn parse_lsappinfo_header(trimmed: &str) -> Option<(String, bool)> {
    // Format: `1) "Finder" ASN:0x0-0x12012: (in front)`
    let paren_idx = trimmed.find(") \"")?;
    if !trimmed[..paren_idx].chars().all(|c| c.is_ascii_digit()) || paren_idx == 0 {
        return None;
    }
    let after_open = &trimmed[paren_idx + 3..];
    let asn_marker = "\" ASN:";
    let end_quote = after_open.find(asn_marker)?;
    let name = after_open[..end_quote].replace("\\\"", "\"");
    let rest = &after_open[end_quote + asn_marker.len()..];
    let in_front = rest.contains("(in front)");
    Some((name, in_front))
}

fn parse_quoted_value(rest: &str) -> Option<String> {
    let trimmed = rest.trim();
    if trimmed.starts_with('[') {
        return None; // e.g. `[ NULL ]`
    }
    let inner = trimmed.strip_prefix('"')?;
    let end = inner.rfind('"')?;
    let val = &inner[..end];
    (!val.is_empty()).then(|| val.to_owned())
}

/// Parsed fields from one Spotlight `mdls -plist -` `<dict>` entry or bundle `Info.plist`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlistAppMeta {
    pub bundle_id: Option<String>,
    pub display_name: Option<String>,
    pub bundle_name: Option<String>,
    pub fs_name: Option<String>,
    pub last_used_at: Option<String>,
    pub use_count: Option<u64>,
    pub is_background_only: bool,
    pub is_ui_element: bool,
}

/// Parses the XML plist emitted by `/usr/bin/mdls -plist -` (single `<dict>` for one path, or
/// `<array><dict>...</dict>...</array>` for multiple paths) paired with the corresponding `paths`.
pub fn parse_mdls_plist(xml: &str, paths: &[PathBuf]) -> Vec<InstalledAppInfo> {
    let dicts = extract_top_level_dicts(xml);
    let mut out = Vec::new();
    for (idx, dict_body) in dicts.into_iter().enumerate() {
        let Some(path) = paths.get(idx) else {
            break;
        };
        let meta = parse_plist_dict_fields(dict_body);
        let path_str = path.to_string_lossy().into_owned();
        let fs_stem = meta
            .fs_name
            .as_deref()
            .map(|n| n.strip_suffix(".app").unwrap_or(n))
            .and_then(sanitize_label)
            .or_else(|| app_stem_from_path(&path_str));
        let display_name = meta
            .display_name
            .as_deref()
            .map(|n| n.strip_suffix(".app").unwrap_or(n))
            .and_then(sanitize_label);
        let Some(primary_name) = display_name.clone().or_else(|| fs_stem.clone()) else {
            continue;
        };
        let mut aliases = Vec::new();
        push_alias(&mut aliases, &primary_name);
        if let Some(ref stem) = fs_stem {
            push_alias(&mut aliases, stem);
        }
        if let Some(ref bid) = meta.bundle_id {
            push_alias(&mut aliases, bid);
        }
        out.push(InstalledAppInfo {
            name: primary_name,
            bundle_id: meta.bundle_id,
            path: path_str,
            aliases,
            last_used_at: meta.last_used_at,
            use_count: meta.use_count,
        });
    }
    out
}

/// Parses an XML `Info.plist` file for bundle identity, display/bundle name, and background flags.
pub fn parse_info_plist_xml(xml: &str) -> PlistAppMeta {
    match extract_top_level_dicts(xml).into_iter().next() {
        Some(body) => parse_plist_dict_fields(body),
        None => PlistAppMeta::default(),
    }
}

fn extract_top_level_dicts(xml: &str) -> Vec<&str> {
    let mut dicts = Vec::new();
    let mut pos = 0usize;
    let bytes = xml.as_bytes();
    while let Some(rel_start) = xml[pos..].find("<dict>") {
        let start = pos + rel_start + "<dict>".len();
        let mut depth = 1usize;
        let mut scan = start;
        let mut end = None;
        while scan < bytes.len() {
            let next_open = xml[scan..].find("<dict>").map(|i| scan + i);
            let next_close = xml[scan..].find("</dict>").map(|i| scan + i);
            match (next_open, next_close) {
                (Some(o), Some(c)) if o < c => {
                    depth += 1;
                    scan = o + "<dict>".len();
                }
                (_, Some(c)) => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(c);
                        pos = c + "</dict>".len();
                        break;
                    }
                    scan = c + "</dict>".len();
                }
                _ => {
                    pos = bytes.len();
                    break;
                }
            }
        }
        if let Some(e) = end {
            dicts.push(&xml[start..e]);
        } else {
            break;
        }
    }
    dicts
}

fn parse_plist_dict_fields(dict_body: &str) -> PlistAppMeta {
    let mut meta = PlistAppMeta::default();
    let mut ranking_date: Option<String> = None;
    let mut fallback_date: Option<String> = None;
    let mut pos = 0usize;
    let mut depth = 0usize;

    while pos < dict_body.len() {
        let Some(lt) = dict_body[pos..].find('<').map(|i| pos + i) else {
            break;
        };
        let rest = &dict_body[lt..];
        if rest.starts_with("<dict>") || rest.starts_with("<array>") {
            depth += 1;
            pos = lt + rest.find('>').map_or(1, |i| i + 1);
            continue;
        }
        if rest.starts_with("</dict>") || rest.starts_with("</array>") {
            depth = depth.saturating_sub(1);
            pos = lt + rest.find('>').map_or(1, |i| i + 1);
            continue;
        }
        if depth > 0 {
            pos = lt + rest.find('>').map_or(1, |i| i + 1);
            continue;
        }
        if let Some(after_key) = rest.strip_prefix("<key>")
            && let Some(key_end) = after_key.find("</key>")
        {
            let key = unescape_xml(after_key[..key_end].trim());
            pos = lt + "<key>".len() + key_end + "</key>".len();
            // Advance to next tag for the value.
            let Some(val_lt) = dict_body[pos..].find('<').map(|i| pos + i) else {
                break;
            };
            let val_rest = &dict_body[val_lt..];
            if let Some(s_after) = val_rest.strip_prefix("<string>")
                && let Some(s_end) = s_after.find("</string>")
            {
                let val = unescape_xml(&s_after[..s_end]);
                pos = val_lt + "<string>".len() + s_end + "</string>".len();
                match key.as_str() {
                    "kMDItemCFBundleIdentifier" | "CFBundleIdentifier" => {
                        meta.bundle_id = sanitize_label(&val);
                    }
                    "kMDItemDisplayName" | "CFBundleDisplayName" => {
                        meta.display_name = sanitize_label(&val);
                    }
                    "CFBundleName" => {
                        meta.bundle_name = sanitize_label(&val);
                    }
                    "kMDItemFSName" => {
                        meta.fs_name = sanitize_label(&val);
                    }
                    "LSBackgroundOnly" => {
                        meta.is_background_only =
                            val.trim() == "1" || val.trim().eq_ignore_ascii_case("true");
                    }
                    "LSUIElement" => {
                        meta.is_ui_element =
                            val.trim() == "1" || val.trim().eq_ignore_ascii_case("true");
                    }
                    _ => {}
                }
            } else if let Some(i_after) = val_rest.strip_prefix("<integer>")
                && let Some(i_end) = i_after.find("</integer>")
            {
                let val = i_after[..i_end].trim();
                pos = val_lt + "<integer>".len() + i_end + "</integer>".len();
                if key == "kMDItemUseCount"
                    && let Ok(n) = val.parse::<u64>()
                {
                    meta.use_count = Some(n);
                }
            } else if let Some(d_after) = val_rest.strip_prefix("<date>")
                && let Some(d_end) = d_after.find("</date>")
            {
                let val = d_after[..d_end].trim();
                pos = val_lt + "<date>".len() + d_end + "</date>".len();
                if goat2_contracts::serde_util::is_rfc3339(val) {
                    if key == "kMDItemLastUsedDate_Ranking" {
                        ranking_date = Some(val.to_owned());
                    } else if key == "kMDItemLastUsedDate" {
                        fallback_date = Some(val.to_owned());
                    }
                }
            } else if val_rest.starts_with("<true/>") {
                pos = val_lt + "<true/>".len();
                if key == "LSBackgroundOnly" {
                    meta.is_background_only = true;
                } else if key == "LSUIElement" {
                    meta.is_ui_element = true;
                }
            } else if val_rest.starts_with("<false/>") {
                pos = val_lt + "<false/>".len();
            } else if val_rest.starts_with("<dict>") || val_rest.starts_with("<array>") {
                depth += 1;
                pos = val_lt + val_rest.find('>').map_or(1, |i| i + 1);
            } else {
                pos = val_lt + val_rest.find('>').map_or(1, |i| i + 1);
            }
        } else {
            pos = lt + rest.find('>').map_or(1, |i| i + 1);
        }
    }

    meta.last_used_at = ranking_date.or(fallback_date);
    meta
}

fn unescape_xml(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_owned();
    }
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '&' {
            out.push(c);
            continue;
        }
        let mut entity = String::new();
        let mut closed = false;
        for ec in chars.by_ref() {
            if ec == ';' {
                closed = true;
                break;
            }
            entity.push(ec);
            if entity.len() > 12 {
                break;
            }
        }
        if !closed {
            out.push('&');
            out.push_str(&entity);
            continue;
        }
        match entity.as_str() {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            num if num.starts_with("#x") || num.starts_with("#X") => {
                if let Some(ch) = u32::from_str_radix(&num[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
                {
                    out.push(ch);
                }
            }
            num if num.starts_with('#') => {
                if let Some(ch) = num[1..].parse::<u32>().ok().and_then(char::from_u32) {
                    out.push(ch);
                }
            }
            _ => {
                out.push('&');
                out.push_str(&entity);
                out.push(';');
            }
        }
    }
    out
}

/// Scans application directories (depth <= 2, without descending into `.app` bundles or symlinked
/// subdirectories) and reads XML `Info.plist` files as a zero-TCC fallback/complement to Spotlight.
pub fn scan_applications_dirs(dirs: &[PathBuf]) -> Vec<InstalledAppInfo> {
    let mut results = Vec::new();
    let mut seen_paths = HashSet::new();
    for root in dirs {
        scan_dir_for_apps(root, 0, &mut seen_paths, &mut results);
    }
    results
}

fn scan_dir_for_apps(
    dir: &Path,
    depth: usize,
    seen_paths: &mut HashSet<PathBuf>,
    out: &mut Vec<InstalledAppInfo>,
) {
    if depth > 1 || out.len() >= MAX_DESKTOP_APPS {
        return;
    }
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = read_dir
        .take(MAX_DIR_ENTRIES)
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .collect();
    entries.sort();

    for path in entries {
        if out.len() >= MAX_DESKTOP_APPS {
            break;
        }
        let Ok(lmeta) = fs::symlink_metadata(&path) else {
            continue;
        };
        let is_app = path.extension().and_then(|e| e.to_str()) == Some("app");
        if is_app {
            // Never follow symlinked `.app` bundles: a symlink pointing into ~/Documents,
            // ~/Desktop, iCloud Drive, or a stale network volume could trigger a Files & Folders
            // prompt or stall `@` listing.
            if lmeta.file_type().is_symlink() || !lmeta.is_dir() || !seen_paths.insert(path.clone())
            {
                continue;
            }
            if let Some(app) = read_app_bundle_fallback(&path) {
                out.push(app);
            }
        } else if depth == 0 && !lmeta.file_type().is_symlink() && lmeta.is_dir() {
            // Descend one level for folders like `/Applications/Utilities` or
            // `/System/Applications/Utilities`, never following symlinked folders.
            scan_dir_for_apps(&path, depth + 1, seen_paths, out);
        }
    }
}

fn read_app_bundle_fallback(app_path: &Path) -> Option<InstalledAppInfo> {
    let path_str = app_path.to_string_lossy().into_owned();
    let stem = app_stem_from_path(&path_str)?;
    let info_plist = app_path.join("Contents").join("Info.plist");
    let meta = read_bounded_utf8(&info_plist, MAX_INFO_PLIST_BYTES)
        .map(|xml| parse_info_plist_xml(&xml))
        .unwrap_or_default();

    if meta.is_background_only || meta.is_ui_element {
        return None;
    }
    let primary_name = meta
        .display_name
        .clone()
        .or_else(|| meta.bundle_name.clone())
        .unwrap_or_else(|| stem.clone());
    let mut aliases = Vec::new();
    push_alias(&mut aliases, &primary_name);
    if let Some(ref bn) = meta.bundle_name {
        push_alias(&mut aliases, bn);
    }
    push_alias(&mut aliases, &stem);
    if let Some(ref bid) = meta.bundle_id {
        push_alias(&mut aliases, bid);
    }

    Some(InstalledAppInfo {
        name: primary_name,
        bundle_id: meta.bundle_id,
        path: path_str,
        aliases,
        last_used_at: None,
        use_count: None,
    })
}

fn read_bounded_utf8(path: &Path, max_bytes: usize) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let stat = file.metadata().ok()?;
    if !stat.is_file() {
        return None;
    }
    let to_read = usize::try_from(stat.len())
        .unwrap_or(max_bytes)
        .min(max_bytes);
    let mut buf = vec![0u8; to_read];
    let mut total = 0;
    while total < buf.len() {
        let n = file.read(&mut buf[total..]).ok()?;
        if n == 0 {
            break;
        }
        total += n;
    }
    buf.truncate(total);
    if buf.starts_with(b"bplist00") {
        return None;
    }
    Some(String::from_utf8_lossy(&buf).into_owned())
}

// ---------------------------------------------------------------------------
// Live zero-TCC platform collection (macOS implementation + non-macOS stub)
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
struct InstalledAppsCache {
    fetched_at: Instant,
    home_dir: Option<PathBuf>,
    apps: Vec<InstalledAppInfo>,
}

#[cfg(target_os = "macos")]
fn installed_apps_cache() -> &'static Mutex<Option<InstalledAppsCache>> {
    static CACHE: OnceLock<Mutex<Option<InstalledAppsCache>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

fn collect_live_snapshot(home_dir: Option<&Path>) -> DesktopAppsSnapshot {
    #[cfg(target_os = "macos")]
    {
        macos::collect_snapshot(home_dir)
    }
    #[cfg(target_os = "linux")]
    {
        linux_live::collect_snapshot(home_dir)
    }
    #[cfg(windows)]
    {
        let _ = home_dir;
        windows_live::collect_snapshot()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = home_dir;
        DesktopAppsSnapshot::default()
    }
}

/// Linux: XDG desktop entries (cached like the macOS scan) and this user's `/proc` entries.
#[cfg(target_os = "linux")]
mod linux_live {
    use super::*;
    use std::sync::{Mutex, OnceLock};

    struct Cache {
        fetched_at: Instant,
        dirs: Vec<PathBuf>,
        locale: Option<String>,
        current_desktop: Option<String>,
        apps: Vec<xdg::XdgApp>,
    }

    fn cache() -> &'static Mutex<Option<Cache>> {
        static CACHE: OnceLock<Mutex<Option<Cache>>> = OnceLock::new();
        CACHE.get_or_init(|| Mutex::new(None))
    }

    fn installed(env: &xdg::XdgEnv) -> Vec<xdg::XdgApp> {
        let dirs = xdg::application_dirs(env);
        let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = guard.as_ref()
            && c.fetched_at.elapsed() < INSTALLED_APPS_CACHE_TTL
            && c.dirs == dirs
            && c.locale == env.locale
            && c.current_desktop == env.current_desktop
        {
            return c.apps.clone();
        }
        let apps = xdg::scan_applications(&dirs, env);
        *guard = Some(Cache {
            fetched_at: Instant::now(),
            dirs,
            locale: env.locale.clone(),
            current_desktop: env.current_desktop.clone(),
            apps: apps.clone(),
        });
        apps
    }

    pub fn collect_snapshot(home_dir: Option<&Path>) -> DesktopAppsSnapshot {
        let env = xdg::XdgEnv::from_process(home_dir);
        let apps = installed(&env);
        // SAFETY: getuid has no preconditions and cannot fail.
        let uid = unsafe { libc::getuid() };
        let running = xdg::running_apps(Path::new("/proc"), uid, &apps);
        DesktopAppsSnapshot {
            running,
            installed: apps.into_iter().map(|a| a.info).collect(),
            windows_by_pid: HashMap::new(),
            screen_recording_granted: false,
            accessibility_granted: false,
        }
    }
}

/// Windows: Start Menu shortcuts (cached like the macOS scan) and visible top-level windows.
#[cfg(windows)]
mod windows_live {
    use super::*;
    use std::sync::{Mutex, OnceLock};

    struct Cache {
        fetched_at: Instant,
        roots: Vec<PathBuf>,
        apps: Vec<InstalledAppInfo>,
    }

    fn cache() -> &'static Mutex<Option<Cache>> {
        static CACHE: OnceLock<Mutex<Option<Cache>>> = OnceLock::new();
        CACHE.get_or_init(|| Mutex::new(None))
    }

    fn installed() -> Vec<InstalledAppInfo> {
        let var = |k: &str| {
            std::env::var_os(k)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let roots =
            start_menu::start_menu_roots(var("ProgramData").as_deref(), var("APPDATA").as_deref());
        let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = guard.as_ref()
            && c.fetched_at.elapsed() < INSTALLED_APPS_CACHE_TTL
            && c.roots == roots
        {
            return c.apps.clone();
        }
        let apps = start_menu::scan_start_menu(&roots, &|name| std::env::var(name).ok());
        *guard = Some(Cache {
            fetched_at: Instant::now(),
            roots,
            apps: apps.clone(),
        });
        apps
    }

    pub fn collect_snapshot() -> DesktopAppsSnapshot {
        let installed = installed();
        let windows = win_windows::visible_windows();
        let (running, windows_by_pid) = win_windows::group_windows(
            &windows,
            &win_windows::image_path,
            win_windows::foreground_pid(),
        );
        DesktopAppsSnapshot {
            running,
            installed,
            windows_by_pid,
            screen_recording_granted: true,
            accessibility_granted: true,
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use std::ffi::{CStr, c_char, c_void};
    use std::process::{Command, Stdio};

    const SUBPROCESS_TIMEOUT: Duration = Duration::from_secs(3);

    // CoreGraphics & CoreFoundation FFI (zero TCC prompt).
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGPreflightScreenCaptureAccess() -> bool;
        fn CGWindowListCopyWindowInfo(option: u32, relative_to_window: u32) -> *const c_void;
    }

    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn AXIsProcessTrusted() -> bool;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: *const c_void);
        fn CFArrayGetCount(the_array: *const c_void) -> isize;
        fn CFArrayGetValueAtIndex(the_array: *const c_void, idx: isize) -> *const c_void;
        fn CFDictionaryGetValue(the_dict: *const c_void, key: *const c_void) -> *const c_void;
        fn CFStringCreateWithCString(
            alloc: *const c_void,
            c_str: *const c_char,
            encoding: u32,
        ) -> *const c_void;
        fn CFStringGetCString(
            the_string: *const c_void,
            buffer: *mut c_char,
            buffer_size: isize,
            encoding: u32,
        ) -> bool;
        fn CFNumberGetValue(number: *const c_void, the_type: isize, value_ptr: *mut c_void)
        -> bool;
    }

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_CF_NUMBER_SINT64_TYPE: isize = 4;
    const K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY: u32 = 1 << 0;
    const K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS: u32 = 1 << 4;

    struct CfOwned(*const c_void);
    impl Drop for CfOwned {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` was returned by a CoreFoundation `Create`/`Copy` function.
                unsafe { CFRelease(self.0) };
            }
        }
    }

    fn cf_string_key(name: &CStr) -> Option<CfOwned> {
        // SAFETY: `name` is a valid NUL-terminated UTF-8 C string; returns retained CFStringRef.
        let ptr = unsafe {
            CFStringCreateWithCString(std::ptr::null(), name.as_ptr(), K_CF_STRING_ENCODING_UTF8)
        };
        (!ptr.is_null()).then_some(CfOwned(ptr))
    }

    fn dict_i64(dict: *const c_void, key: &CfOwned) -> Option<i64> {
        // SAFETY: `dict` and `key.0` are valid CoreFoundation references.
        let val = unsafe { CFDictionaryGetValue(dict, key.0) };
        if val.is_null() {
            return None;
        }
        let mut out: i64 = 0;
        // SAFETY: `out` is a valid writable i64 matching `K_CF_NUMBER_SINT64_TYPE`.
        let ok = unsafe {
            CFNumberGetValue(
                val,
                K_CF_NUMBER_SINT64_TYPE,
                (&mut out as *mut i64).cast::<c_void>(),
            )
        };
        ok.then_some(out)
    }

    fn dict_string(dict: *const c_void, key: &CfOwned) -> Option<String> {
        // SAFETY: `dict` and `key.0` are valid CoreFoundation references.
        let val = unsafe { CFDictionaryGetValue(dict, key.0) };
        if val.is_null() {
            return None;
        }
        let mut buf = [0u8; 1024];
        // SAFETY: `buf` is writable for `buf.len()` bytes; `CFStringGetCString` writes NUL-terminated UTF-8.
        let ok = unsafe {
            CFStringGetCString(
                val,
                buf.as_mut_ptr().cast::<c_char>(),
                buf.len() as isize,
                K_CF_STRING_ENCODING_UTF8,
            )
        };
        if !ok {
            return None;
        }
        let cstr = CStr::from_bytes_until_nul(&buf).ok()?;
        Some(cstr.to_string_lossy().into_owned())
    }

    /// Reads visible layer-0 window titles by PID. MUST ONLY be called when
    /// `CGPreflightScreenCaptureAccess()` has already returned `true`.
    fn collect_visible_windows_when_permitted() -> HashMap<u32, Vec<DesktopAppWindow>> {
        let mut map: HashMap<u32, Vec<DesktopAppWindow>> = HashMap::new();
        // SAFETY: read-only window-server query; called only after preflight returned true.
        let arr_ptr = unsafe {
            CGWindowListCopyWindowInfo(
                K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY | K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS,
                0,
            )
        };
        if arr_ptr.is_null() {
            return map;
        }
        let arr = CfOwned(arr_ptr);
        let (Some(k_layer), Some(k_pid), Some(k_num), Some(k_name)) = (
            cf_string_key(c"kCGWindowLayer"),
            cf_string_key(c"kCGWindowOwnerPID"),
            cf_string_key(c"kCGWindowNumber"),
            cf_string_key(c"kCGWindowName"),
        ) else {
            return map;
        };

        // SAFETY: `arr.0` is a valid CFArrayRef.
        let count = unsafe { CFArrayGetCount(arr.0) };
        for i in 0..count {
            // SAFETY: `i` is in `0..count`.
            let dict = unsafe { CFArrayGetValueAtIndex(arr.0, i) };
            if dict.is_null() {
                continue;
            }
            if dict_i64(dict, &k_layer) != Some(0) {
                continue;
            }
            let Some(pid) = dict_i64(dict, &k_pid).and_then(|v| u32::try_from(v).ok()) else {
                continue;
            };
            let Some(window_id) = dict_i64(dict, &k_num)
                .and_then(|v| u64::try_from(v).ok())
                .filter(|&id| id > 0)
            else {
                continue;
            };
            let Some(title) = dict_string(dict, &k_name).and_then(|s| sanitize_label(&s)) else {
                continue;
            };
            let entry = map.entry(pid).or_default();
            if entry.len() < MAX_DESKTOP_APP_WINDOWS
                && !entry.iter().any(|w| w.window_id == window_id)
            {
                entry.push(DesktopAppWindow { window_id, title });
            }
        }
        map
    }

    fn run_command_bounded(cmd: &mut Command, timeout: Duration) -> Option<Vec<u8>> {
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
        let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()).ok()?;
        let mut stdout = child.stdout.take()?;
        let reader = std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = (&mut stdout).take(4 * 1024 * 1024).read_to_end(&mut buf);
            buf
        });
        let deadline = Instant::now() + timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        let bytes = reader.join().ok()?;
        status.filter(|s| s.success()).map(|_| bytes)
    }

    fn collect_running_apps() -> Vec<RunningAppInfo> {
        let mut cmd = Command::new("/usr/bin/lsappinfo");
        cmd.arg("list");
        let Some(bytes) = run_command_bounded(&mut cmd, SUBPROCESS_TIMEOUT) else {
            return Vec::new();
        };
        parse_lsappinfo_list(&String::from_utf8_lossy(&bytes))
    }

    fn application_dirs(home_dir: Option<&Path>) -> Vec<PathBuf> {
        let mut dirs = vec![
            PathBuf::from("/Applications"),
            PathBuf::from("/System/Applications"),
        ];
        if let Some(home) = home_dir {
            let user_apps = home.join("Applications");
            if user_apps.is_dir() {
                dirs.push(user_apps);
            }
        }
        dirs
    }

    fn collect_installed_apps_spotlight(dirs: &[PathBuf]) -> Vec<InstalledAppInfo> {
        let mut mdfind = Command::new("/usr/bin/mdfind");
        let mut has_dir = false;
        for dir in dirs {
            if dir.is_dir() {
                mdfind.arg("-onlyin").arg(dir);
                has_dir = true;
            }
        }
        if !has_dir {
            return Vec::new();
        }
        mdfind.arg("kMDItemContentType == \"com.apple.application-bundle\"");
        let Some(out) = run_command_bounded(&mut mdfind, SUBPROCESS_TIMEOUT) else {
            return Vec::new();
        };
        let mut paths: Vec<PathBuf> = String::from_utf8_lossy(&out)
            .lines()
            .map(str::trim)
            .filter(|l| l.ends_with(".app") && !l.is_empty())
            .map(PathBuf::from)
            .collect();
        paths.sort();
        paths.dedup();
        paths.truncate(MAX_MDLS_BATCH);
        if paths.is_empty() {
            return Vec::new();
        }

        let mut mdls = Command::new("/usr/bin/mdls");
        mdls.args([
            "-plist",
            "-",
            "-name",
            "kMDItemCFBundleIdentifier",
            "-name",
            "kMDItemDisplayName",
            "-name",
            "kMDItemFSName",
            "-name",
            "kMDItemUseCount",
            "-name",
            "kMDItemLastUsedDate_Ranking",
            "-name",
            "kMDItemLastUsedDate",
        ]);
        for p in &paths {
            mdls.arg(p);
        }
        let Some(plist_bytes) = run_command_bounded(&mut mdls, SUBPROCESS_TIMEOUT) else {
            return Vec::new();
        };
        parse_mdls_plist(&String::from_utf8_lossy(&plist_bytes), &paths)
    }

    fn collect_installed_apps_cached(home_dir: Option<&Path>) -> Vec<InstalledAppInfo> {
        let home_owned = home_dir.map(Path::to_path_buf);
        if let Ok(guard) = installed_apps_cache().lock()
            && let Some(ref cached) = *guard
            && cached.home_dir == home_owned
            && cached.fetched_at.elapsed() < INSTALLED_APPS_CACHE_TTL
        {
            return cached.apps.clone();
        }

        let dirs = application_dirs(home_dir);
        // Spotlight index first (gives lastUsedAt, useCount, localized displayName + English FSName),
        // complemented by bounded folder scan so newly dropped / non-indexed apps always appear.
        let mut installed = collect_installed_apps_spotlight(&dirs);
        let fallback = scan_applications_dirs(&dirs);
        let mut seen_paths: HashSet<String> = installed.iter().map(|a| a.path.clone()).collect();
        for app in fallback {
            if seen_paths.insert(app.path.clone()) {
                installed.push(app);
            }
        }

        if let Ok(mut guard) = installed_apps_cache().lock() {
            *guard = Some(InstalledAppsCache {
                fetched_at: Instant::now(),
                home_dir: home_owned,
                apps: installed.clone(),
            });
        }
        installed
    }

    pub fn collect_snapshot(home_dir: Option<&Path>) -> DesktopAppsSnapshot {
        // SAFETY: Both calls are strictly read-only TCC preflight checks and NEVER prompt.
        let screen_recording_granted = unsafe { CGPreflightScreenCaptureAccess() };
        let accessibility_granted = unsafe { AXIsProcessTrusted() };

        let running = collect_running_apps();
        let installed = collect_installed_apps_cached(home_dir);
        let windows_by_pid = if screen_recording_granted {
            collect_visible_windows_when_permitted()
        } else {
            HashMap::new()
        };

        DesktopAppsSnapshot {
            running,
            installed,
            windows_by_pid,
            screen_recording_granted,
            accessibility_granted,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lsappinfo_list_foreground_and_frontmost_only() {
        let sample = r#"
 1) "Control Center" ASN:0x0-0x39039:
    bundleID="com.apple.controlcenter"
    bundle path="/System/Library/CoreServices/ControlCenter.app"
    pid = 1038 type="UIElement" flavor=3
 2) "Safari" ASN:0x0-0x44044: (in front)
    bundleID="com.apple.Safari"
    bundle path="/Applications/Safari.app"
    pid = 2048 type="Foreground" flavor=3
 3) "Notes" ASN:0x0-0x55055:
    bundleID="com.apple.Notes"
    bundle path="/System/Applications/Notes.app"
    pid = 3099 type="Foreground" flavor=3
 4) "backgroundd" ASN:0x0-0x66066:
    bundleID=[ NULL ]
    bundle path="/usr/libexec/backgroundd"
    pid = 4000 type="BackgroundOnly" flavor=3
"#;
        let parsed = parse_lsappinfo_list(sample);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].name, "Safari");
        assert_eq!(parsed[0].bundle_id.as_deref(), Some("com.apple.Safari"));
        assert_eq!(parsed[0].pid, Some(2048));
        assert!(parsed[0].frontmost);
        assert_eq!(parsed[1].name, "Notes");
        assert!(!parsed[1].frontmost);
    }

    #[test]
    fn parses_mdls_plist_with_localized_aliases_and_spotlight_ranking() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<array>
	<dict>
		<key>kMDItemCFBundleIdentifier</key>
		<string>com.apple.Notes</string>
		<key>kMDItemDisplayName</key>
		<string>메모</string>
		<key>kMDItemFSName</key>
		<string>Notes.app</string>
		<key>kMDItemLastUsedDate_Ranking</key>
		<date>2026-12-01T14:00:00Z</date>
		<key>kMDItemUseCount</key>
		<integer>25</integer>
	</dict>
	<dict>
		<key>kMDItemCFBundleIdentifier</key>
		<string>com.example.Amp</string>
		<key>kMDItemDisplayName</key>
		<string>Q&amp;A Studio</string>
		<key>kMDItemFSName</key>
		<string>QAStudio.app</string>
	</dict>
</array>
</plist>"#;
        let paths = vec![
            PathBuf::from("/System/Applications/Notes.app"),
            PathBuf::from("/Applications/QAStudio.app"),
        ];
        let parsed = parse_mdls_plist(xml, &paths);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].name, "메모");
        assert_eq!(parsed[0].bundle_id.as_deref(), Some("com.apple.Notes"));
        assert_eq!(parsed[0].aliases, vec!["메모", "Notes", "com.apple.Notes"]);
        assert_eq!(
            parsed[0].last_used_at.as_deref(),
            Some("2026-12-01T14:00:00Z")
        );
        assert_eq!(parsed[0].use_count, Some(25));
        assert_eq!(parsed[1].name, "Q&A Studio");
        assert_eq!(
            parsed[1].aliases,
            vec!["Q&A Studio", "QAStudio", "com.example.Amp"]
        );
    }

    #[test]
    fn scans_application_bundles_fallback_and_skips_ui_elements() {
        let tmp = tempfile::tempdir().unwrap();
        let apps_dir = tmp.path().join("Applications");
        let notes_plist = apps_dir.join("Notes.app/Contents");
        fs::create_dir_all(&notes_plist).unwrap();
        fs::write(
            notes_plist.join("Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>com.apple.Notes</string>
  <key>CFBundleDisplayName</key><string>메모</string>
  <key>CFBundleName</key><string>Notes</string>
</dict></plist>"#,
        )
        .unwrap();

        let helper_plist = apps_dir.join("MenuHelper.app/Contents");
        fs::create_dir_all(&helper_plist).unwrap();
        fs::write(
            helper_plist.join("Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>com.example.helper</string>
  <key>LSUIElement</key><true/>
</dict></plist>"#,
        )
        .unwrap();

        #[cfg(unix)]
        {
            let external = tmp.path().join("Outside.app/Contents");
            fs::create_dir_all(&external).unwrap();
            fs::write(
                external.join("Info.plist"),
                r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>com.example.outside</string>
  <key>CFBundleDisplayName</key><string>Outside</string>
</dict></plist>"#,
            )
            .unwrap();
            std::os::unix::fs::symlink(tmp.path().join("Outside.app"), apps_dir.join("Linked.app"))
                .unwrap();
        }

        let scanned = scan_applications_dirs(&[apps_dir]);
        assert_eq!(scanned.len(), 1);
        assert_eq!(scanned[0].name, "메모");
        assert_eq!(scanned[0].bundle_id.as_deref(), Some("com.apple.Notes"));
        assert!(scanned[0].aliases.contains(&"Notes".to_owned()));
        assert!(scanned[0].aliases.contains(&"com.apple.Notes".to_owned()));
    }

    #[test]
    fn merge_excludes_goat_cuaservice_and_secrets_gates_windows_and_ranks_correctly() {
        let running = vec![
            RunningAppInfo {
                name: "GOAT 2 (Dev)".into(),
                bundle_id: Some("si.goat.goat2.dev".into()),
                path: Some("/Applications/GOAT 2 (Dev).app".into()),
                pid: Some(10),
                frontmost: false,
            },
            RunningAppInfo {
                name: "CUAService".into(),
                bundle_id: Some("si.goat.goat2.dev.computer-use".into()),
                path: Some("/Applications/GOAT Computer Use.app".into()),
                pid: Some(11),
                frontmost: false,
            },
            RunningAppInfo {
                name: "1Password".into(),
                bundle_id: Some("com.1password.1password".into()),
                path: Some("/Applications/1Password.app".into()),
                pid: Some(12),
                frontmost: false,
            },
            RunningAppInfo {
                name: "Notes".into(),
                bundle_id: Some("com.apple.Notes".into()),
                path: Some("/System/Applications/Notes.app".into()),
                pid: Some(20),
                frontmost: false,
            },
            RunningAppInfo {
                name: "Safari".into(),
                bundle_id: Some("com.apple.Safari".into()),
                path: Some("/Applications/Safari.app".into()),
                pid: Some(30),
                frontmost: true,
            },
        ];
        let installed = vec![
            InstalledAppInfo {
                name: "메모".into(),
                bundle_id: Some("com.apple.Notes".into()),
                path: "/System/Applications/Notes.app".into(),
                aliases: vec!["메모".into(), "Notes".into(), "com.apple.Notes".into()],
                last_used_at: Some("2026-12-01T10:00:00Z".into()),
                use_count: Some(12),
            },
            InstalledAppInfo {
                name: "Slack".into(),
                bundle_id: Some("com.tinyspeck.slackmacgap".into()),
                path: "/Applications/Slack.app".into(),
                aliases: vec!["Slack".into()],
                last_used_at: Some("2026-12-01T12:00:00Z".into()),
                use_count: Some(50),
            },
            InstalledAppInfo {
                name: "Calculator".into(),
                bundle_id: Some("com.apple.calculator".into()),
                path: "/System/Applications/Calculator.app".into(),
                aliases: vec!["Calculator".into()],
                last_used_at: Some("2026-11-01T08:00:00Z".into()),
                use_count: Some(2),
            },
        ];
        let mut windows = HashMap::new();
        windows.insert(
            30,
            vec![DesktopAppWindow {
                window_id: 1001,
                title: "GOAT Docs".into(),
            }],
        );

        // When window_titles_available is false (no Screen Recording grant), windows MUST be empty.
        let without_titles = merge_desktop_apps(
            &running,
            &installed,
            &windows,
            false,
            &["COM.APPLE.NOTES".into()],
        );
        assert_eq!(
            without_titles
                .iter()
                .map(|a| a.id.as_str())
                .collect::<Vec<_>>(),
            vec![
                "com.apple.Safari",
                "com.apple.Notes",
                "com.tinyspeck.slackmacgap",
                "com.apple.calculator",
            ]
        );
        assert!(without_titles[0].frontmost);
        assert!(without_titles[0].windows.is_empty());
        assert!(without_titles[1].running && without_titles[1].installed);
        assert!(without_titles[1].always_allowed);
        assert_eq!(without_titles[1].name, "메모");
        assert!(without_titles[1].aliases.contains(&"Notes".to_owned()));

        // When window_titles_available is true, Safari includes its visible window title.
        let with_titles = merge_desktop_apps(&running, &installed, &windows, true, &[]);
        assert_eq!(with_titles[0].windows.len(), 1);
        assert_eq!(with_titles[0].windows[0].title, "GOAT Docs");
    }

    #[test]
    fn unavailable_reason_covers_all_degraded_states() {
        assert_eq!(
            resolve_unavailable_reason(&ComputerUsePlatform::Macos, true, true, true, true),
            Some(DesktopAppsUnavailableReason::ComputerUseDisabled)
        );
        assert_eq!(
            resolve_unavailable_reason(&ComputerUsePlatform::Linux, false, false, false, false),
            Some(DesktopAppsUnavailableReason::HelperUnavailable)
        );
        // Windows and Linux have no grant the listing could read without prompting: with the
        // engine present the listing is available whatever the macOS-only grant flags say.
        assert_eq!(
            resolve_unavailable_reason(&ComputerUsePlatform::Linux, false, true, true, true),
            None
        );
        assert_eq!(
            resolve_unavailable_reason(&ComputerUsePlatform::Linux, false, true, false, false),
            None
        );
        assert_eq!(
            resolve_unavailable_reason(&ComputerUsePlatform::Windows, false, false, false, false),
            Some(DesktopAppsUnavailableReason::HelperUnavailable)
        );
        assert_eq!(
            resolve_unavailable_reason(&ComputerUsePlatform::Windows, false, true, true, true),
            None
        );
        assert_eq!(
            resolve_unavailable_reason(&ComputerUsePlatform::Windows, false, true, false, false),
            None
        );
        assert_eq!(
            resolve_unavailable_reason(&ComputerUsePlatform::Windows, true, true, true, true),
            Some(DesktopAppsUnavailableReason::ComputerUseDisabled)
        );
        assert_eq!(
            resolve_unavailable_reason(&ComputerUsePlatform::Macos, false, false, true, true),
            Some(DesktopAppsUnavailableReason::HelperUnavailable)
        );
        assert_eq!(
            resolve_unavailable_reason(&ComputerUsePlatform::Macos, false, true, false, true),
            Some(DesktopAppsUnavailableReason::PermissionsNeeded)
        );
        assert_eq!(
            resolve_unavailable_reason(&ComputerUsePlatform::Macos, false, true, true, false),
            Some(DesktopAppsUnavailableReason::PermissionsNeeded)
        );
        assert_eq!(
            resolve_unavailable_reason(&ComputerUsePlatform::Macos, false, true, true, true),
            None
        );
    }

    struct FakeProvider(DesktopAppsSnapshot);
    impl DesktopAppsProvider for FakeProvider {
        fn snapshot(&self, _home_dir: Option<&Path>) -> DesktopAppsSnapshot {
            self.0.clone()
        }
    }

    /// Reads this machine's live desktop (run on purpose on a Windows or Linux desktop:
    /// `cargo test -p goat2-host-cua --lib live_desktop_apps -- --ignored --nocapture`).
    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    #[ignore = "reads the live desktop"]
    fn live_desktop_apps_listing_on_windows_and_linux() {
        assert!(serves());
        let ctx = ListDesktopAppsContext {
            thread_id: None,
            always_allowed_apps: &[],
            computer_use_enabled: true,
            computer_use_disabled_by_setting: false,
            has_app_engine: true,
            home_dir: None,
        };
        let started = Instant::now();
        let listing = list_desktop_apps(&ctx, None);
        let elapsed = started.elapsed();
        assert_eq!(listing.unavailable_reason, None);
        let running = listing.apps.iter().filter(|a| a.running).count();
        let windows: usize = listing.apps.iter().map(|a| a.windows.len()).sum();
        println!(
            "platform={:?} apps={} running={} windows={} titles={} elapsed={elapsed:?}",
            listing.platform,
            listing.apps.len(),
            running,
            windows,
            listing.window_titles_available
        );
        for app in listing.apps.iter().take(8) {
            println!(
                "  {} | id={} running={} frontmost={} installed={} windows={}",
                app.name,
                app.id,
                app.running,
                app.frontmost,
                app.installed,
                app.windows.len()
            );
        }
        assert!(!listing.apps.is_empty(), "no apps found on this desktop");
    }

    #[test]
    fn find_app_bundle_path_and_enrich_desktop_app_icons_work_zero_tcc() {
        let dir = tempfile::tempdir().unwrap();
        let apps_root = dir.path().join("Applications");
        let cache_dir = dir.path().join("cache").join("native-app-icons");
        let notes_app = apps_root.join("Notes.app");
        let res = notes_app.join("Contents").join("Resources");
        fs::create_dir_all(&res).unwrap();
        fs::write(
            notes_app.join("Contents").join("Info.plist"),
            br#"<plist><dict><key>CFBundleIconFile</key><string>AppIcon</string></dict></plist>"#,
        )
        .unwrap();
        let png64 = crate::assets::app_icons::tests::make_test_png(64, 64);
        let icns = crate::assets::app_icons::tests::make_test_icns(&[(b"icp6", &png64)]);
        fs::write(res.join("AppIcon.icns"), &icns).unwrap();
        let notes_path = notes_app.to_string_lossy().into_owned();

        let provider = FakeProvider(DesktopAppsSnapshot {
            accessibility_granted: false,
            screen_recording_granted: false,
            running: Vec::new(),
            installed: vec![InstalledAppInfo {
                name: "메모".to_string(),
                bundle_id: Some("com.apple.Notes".to_string()),
                path: notes_path.clone(),
                aliases: vec!["메모".to_string(), "Notes".to_string()],
                last_used_at: None,
                use_count: None,
            }],
            windows_by_pid: HashMap::new(),
        });

        assert_eq!(
            find_app_bundle_path(
                &NativeAppIconRef::BundleId {
                    bundle_id: "com.apple.notes".to_string(),
                },
                None,
                Some(&provider),
            ),
            Some(notes_path.clone())
        );
        assert_eq!(
            find_app_bundle_path(
                &NativeAppIconRef::AppId {
                    app_id: "com.apple.Notes".to_string(),
                },
                None,
                Some(&provider),
            ),
            Some(notes_path.clone())
        );
        assert_eq!(
            find_app_bundle_path(
                &NativeAppIconRef::DisplayName {
                    display_name: "Notes".to_string(),
                },
                None,
                Some(&provider),
            ),
            Some(notes_path.clone())
        );

        let ctx = ListDesktopAppsContext {
            thread_id: None,
            always_allowed_apps: &[],
            computer_use_enabled: true,
            computer_use_disabled_by_setting: false,
            has_app_engine: true,
            home_dir: None,
        };
        let mut listing = list_desktop_apps(&ctx, Some(&provider));
        assert_eq!(listing.apps.len(), 1);
        assert!(listing.apps[0].icon_url.is_none());

        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let store = std::sync::Arc::new(store);
        let resolver = crate::assets::app_icons::NativeAppIconResolver::with_config(
            cache_dir,
            vec![apps_root],
            64,
            1024 * 1024,
        );
        let assets = crate::assets::AssetService::new(
            dir.path().join("threads"),
            store,
            Some(dir.path().to_path_buf()),
        )
        .with_app_icons(resolver);

        enrich_desktop_app_icons(&mut listing.apps, &assets);
        let icon_url = listing.apps[0]
            .icon_url
            .as_deref()
            .expect("icon_url attached");
        assert!(icon_url.starts_with("/api/assets/"));
        assert!(icon_url.ends_with("/native-app-icon.png"));
    }
}
