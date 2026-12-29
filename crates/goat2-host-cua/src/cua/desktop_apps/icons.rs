use super::*;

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
    let mut snapshot: Option<DesktopAppsSnapshot> = None;
    for target in targets.iter_mut() {
        if target.kind != "app" || target.icon_hash.is_some() {
            continue;
        }
        let snap = snapshot.get_or_insert_with(|| collect_live_snapshot(home_dir));
        let bundle_path = target
            .bundle_id
            .as_deref()
            .filter(|b| !b.trim().is_empty())
            .and_then(|b| find_bundle_path_in_snapshot_by_identifier(snap, &app_key(b)))
            .or_else(|| {
                let key = app_key(&target.label);
                (!key.is_empty())
                    .then(|| find_bundle_path_in_snapshot_by_name(snap, &key))
                    .flatten()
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

pub(super) fn collect_snapshot_for_icons(
    home_dir: Option<&Path>,
    provider: Option<&dyn DesktopAppsProvider>,
) -> DesktopAppsSnapshot {
    match provider {
        Some(p) => p.snapshot(home_dir),
        None => collect_live_snapshot(home_dir),
    }
}

pub(super) fn is_app_path_str(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("app"))
}

pub(super) fn find_bundle_path_by_identifier(
    needle: &str,
    home_dir: Option<&Path>,
    provider: Option<&dyn DesktopAppsProvider>,
) -> Option<String> {
    let target = app_key(needle);
    if target.is_empty() {
        return None;
    }
    let snapshot = collect_snapshot_for_icons(home_dir, provider);
    find_bundle_path_in_snapshot_by_identifier(&snapshot, &target)
}

pub(super) fn find_bundle_path_in_snapshot_by_identifier(
    snapshot: &DesktopAppsSnapshot,
    target: &str,
) -> Option<String> {
    if target.is_empty() {
        return None;
    }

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
    find_bundle_path_in_snapshot_by_name(snapshot, target)
}

pub(super) fn find_bundle_path_by_display_name(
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

pub(super) fn find_bundle_path_in_snapshot_by_name(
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

pub(super) fn push_alias(aliases: &mut Vec<String>, raw: &str) {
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

pub(super) fn app_stem_from_path(path: &str) -> Option<String> {
    let p = Path::new(path);
    if p.extension().and_then(|e| e.to_str()) == Some("app") {
        p.file_stem()
            .and_then(|s| s.to_str())
            .and_then(sanitize_label)
    } else {
        None
    }
}

pub(super) fn sanitize_label(raw: &str) -> Option<String> {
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

pub(super) fn sanitize_path(raw: &str) -> Option<String> {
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

pub(super) fn truncate_utf16(s: &str, max_units: usize) -> &str {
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
