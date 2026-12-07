//! The helper resolution cache: policy keys, path fingerprints and cached launch resolutions.

use super::*;

/// Result of resolving which computer use helper the host should run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperResolution {
    pub helper: Option<HelperApp>,
    pub diagnostic_reason: Option<String>,
}

/// Default TTL for the in-memory helper/driver stat-fingerprint cache (`DF-102`).
pub const HELPER_RESOLUTION_CACHE_TTL: Duration = Duration::from_secs(120);

/// Shorter TTL for negative (missing/unusable) resolution entries so transient probe errors
/// recover promptly while still stopping per-poll subprocess storms.
pub(super) const HELPER_NEGATIVE_CACHE_TTL: Duration = Duration::from_secs(15);

/// Stat fingerprint of one path (app bundle, bundled helper, active managed helper, driver,
/// Info.plist, CodeResources, version floor, or rejected link). Any change in existence, device,
/// inode, size, mtime, or ctime immediately invalidates cached helper resolutions (`DF-102`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PathStatFingerprint {
    pub path: PathBuf,
    pub exists: bool,
    pub dev: u64,
    pub inode: u64,
    pub size: u64,
    pub mtime_secs: u64,
    pub mtime_nanos: u32,
    pub ctime_secs: i64,
    pub ctime_nanos: i64,
}

impl PathStatFingerprint {
    pub fn capture(path: &Path) -> Self {
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return Self {
                path: path.to_path_buf(),
                exists: false,
                dev: 0,
                inode: 0,
                size: 0,
                mtime_secs: 0,
                mtime_nanos: 0,
                ctime_secs: 0,
                ctime_nanos: 0,
            };
        };
        let (mtime_secs, mtime_nanos) = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| (d.as_secs(), d.subsec_nanos()))
            .unwrap_or((0, 0));
        #[cfg(unix)]
        let (dev, inode, ctime_secs, ctime_nanos) = {
            use std::os::unix::fs::MetadataExt;
            (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec())
        };
        #[cfg(not(unix))]
        let (dev, inode, ctime_secs, ctime_nanos) = (0, 0, 0, 0);
        Self {
            path: path.to_path_buf(),
            exists: true,
            dev,
            inode,
            size: meta.len(),
            mtime_secs,
            mtime_nanos,
            ctime_secs,
            ctime_nanos,
        }
    }
}

/// Environment policy inputs that affect helper resolution validity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HelperPolicyKey {
    pub gatekeeper: GatekeeperPolicy,
    pub allow_downgrade: bool,
}

impl HelperPolicyKey {
    pub fn from_env() -> Self {
        Self {
            gatekeeper: GatekeeperPolicy::from_env(),
            allow_downgrade: std::env::var(ALLOW_HELPER_DOWNGRADE_ENV)
                .ok()
                .is_some_and(|v| {
                    matches!(
                        v.trim().to_ascii_lowercase().as_str(),
                        "1" | "true" | "yes" | "on"
                    )
                }),
        }
    }
}

/// Lookup key for [HelperResolutionCache].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HelperCacheLookupKey {
    pub data_dir: PathBuf,
    pub host_exe: Option<PathBuf>,
    pub helper_env: Option<std::ffi::OsString>,
    pub driver_env: Option<std::ffi::OsString>,
    pub policy: HelperPolicyKey,
}

/// Cached helper + direct driver resolution outcome returned by [HelperResolutionCache].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedLaunchResolution {
    pub helper: HelperResolution,
    pub direct_driver: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub(super) struct CachedHelperEntry {
    pub(super) value: CachedLaunchResolution,
    pub(super) fingerprints: Vec<PathStatFingerprint>,
    pub(super) recorded_at: std::time::Instant,
    pub(super) computed_while_busy: bool,
}

/// In-memory stat-fingerprint cache for `resolve_for_host` / `resolve_helper` (`DF-102`).
///
/// Keyed by `(data_dir, host_exe, helper_env, driver_env, policy)` and validated on every read
/// against live `symlink_metadata` (inode + mtime + ctime + size) for the app bundle, bundled
/// helper, active managed helper, and driver paths so any on-disk change invalidates immediately.
#[derive(Debug)]
pub struct HelperResolutionCache {
    pub(super) ttl: Duration,
    pub(super) entries: std::collections::HashMap<HelperCacheLookupKey, CachedHelperEntry>,
}

impl HelperResolutionCache {
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            entries: std::collections::HashMap::new(),
        }
    }

    pub fn get(
        &self,
        key: &HelperCacheLookupKey,
        busy: bool,
        now: std::time::Instant,
    ) -> Option<CachedLaunchResolution> {
        let entry = self.entries.get(key)?;
        // A resolution computed while `busy == true` may have deferred an upgrade swap; once
        // `busy == false`, miss so the installer can finish the swap.
        if entry.computed_while_busy && !busy {
            return None;
        }
        let has_usable = entry.value.helper.helper.is_some() || entry.value.direct_driver.is_some();
        let max_age = if has_usable {
            self.ttl
        } else {
            self.ttl.min(HELPER_NEGATIVE_CACHE_TTL)
        };
        if now.saturating_duration_since(entry.recorded_at) >= max_age {
            return None;
        }
        let fresh = entry
            .fingerprints
            .iter()
            .all(|fp| PathStatFingerprint::capture(&fp.path) == *fp);
        fresh.then(|| entry.value.clone())
    }

    pub fn put(
        &mut self,
        key: HelperCacheLookupKey,
        value: CachedLaunchResolution,
        fingerprints: Vec<PathStatFingerprint>,
        busy: bool,
        now: std::time::Instant,
    ) {
        if self.entries.len() >= 64 {
            self.entries.clear();
        }
        self.entries.insert(
            key,
            CachedHelperEntry {
                value,
                fingerprints,
                recorded_at: now,
                computed_while_busy: busy,
            },
        );
    }
}

pub(super) fn push_bundle_fingerprints(out: &mut Vec<PathStatFingerprint>, bundle: &Path) {
    out.push(PathStatFingerprint::capture(bundle));
    out.push(PathStatFingerprint::capture(
        &bundle.join("Contents").join("Info.plist"),
    ));
    out.push(PathStatFingerprint::capture(
        &bundle
            .join("Contents")
            .join("_CodeSignature")
            .join("CodeResources"),
    ));
    out.push(PathStatFingerprint::capture(&helper_driver_path(bundle)));
}

pub(crate) fn collect_resolution_fingerprints(
    data_dir: &Path,
    host_exe: Option<&Path>,
    app_bundle: Option<&Path>,
    source_bundle: Option<&Path>,
    resolved: &CachedLaunchResolution,
    helper_env: Option<&OsStr>,
) -> Vec<PathStatFingerprint> {
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut add = |p: PathBuf| {
        if !paths.contains(&p) {
            paths.push(p);
        }
    };
    if let Some(exe) = host_exe {
        add(exe.to_path_buf());
        if let Some(parent) = exe.parent() {
            add(parent.join(crate::cua::driver::BUNDLED_DRIVER));
        }
    }
    if let Some(app) = app_bundle {
        add(app.to_path_buf());
        add(app.join("Contents").join("Info.plist"));
        add(app
            .join("Contents")
            .join("_CodeSignature")
            .join("CodeResources"));
        add(app.join("Contents").join("Helpers"));
    }
    let managed_root = data_dir.join(MANAGED_HELPER_DIR);
    let legacy_active = managed_root.join(LEGACY_MANAGED_HELPER_APP_NAME);
    add(managed_root.clone());
    add(managed_root.join(HELPER_PEER_LOCKS_DIR));
    add(managed_root.join(HELPER_VERSION_FLOOR_FILE));
    add(managed_root.join("rejected"));
    if let Some(platform) = crate::cua::provision::TargetPlatform::current() {
        let cache_dir = crate::cua::provision::cache_dir_for(data_dir, platform);
        add(cache_dir.clone());
        add(cache_dir.join(crate::cua::provision::VERIFIED_MANIFEST_FILE));
        add(cache_dir.join(platform.driver_file_name()));
    }
    let mut fps = Vec::with_capacity(paths.len() + 12);
    for p in &paths {
        fps.push(PathStatFingerprint::capture(p));
    }
    if legacy_active.exists() {
        push_bundle_fingerprints(&mut fps, &legacy_active);
    }
    if let Some(source) = source_bundle {
        push_bundle_fingerprints(&mut fps, source);
        let bundle_id = resolved
            .helper
            .helper
            .as_ref()
            .map(|h| h.bundle_id.as_str())
            .unwrap_or("");
        let display_name = crate::cua::permissions::read_bundle_display_name(source);
        let active_name = helper_app_dir_name(display_name.as_deref(), source, bundle_id);
        let managed_active = managed_root.join(&active_name);
        if managed_active != legacy_active && managed_active.exists() {
            push_bundle_fingerprints(&mut fps, &managed_active);
        }
    }
    if let Some(helper) = resolved.helper.helper.as_ref() {
        push_bundle_fingerprints(&mut fps, &helper.app);
        fps.push(PathStatFingerprint::capture(&helper.executable));
    }
    if let Some(driver) = resolved.direct_driver.as_ref() {
        fps.push(PathStatFingerprint::capture(driver));
    }
    if let Some(env_path) = helper_env.filter(|v| !v.is_empty()) {
        push_bundle_fingerprints(&mut fps, Path::new(env_path));
    }
    // Deduplicate by path so repeated captures are minimal.
    let mut seen = std::collections::HashSet::new();
    fps.retain(|fp| seen.insert(fp.path.clone()));
    fps
}

pub(super) static HELPER_RESOLUTION_CACHE: std::sync::LazyLock<
    std::sync::Mutex<HelperResolutionCache>,
> = std::sync::LazyLock::new(|| {
    std::sync::Mutex::new(HelperResolutionCache::new(HELPER_RESOLUTION_CACHE_TTL))
});
