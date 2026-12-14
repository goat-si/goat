use super::*;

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

pub(super) fn collect_live_snapshot(home_dir: Option<&Path>) -> DesktopAppsSnapshot {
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
pub(super) mod macos {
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

    pub fn inventory(home_dir: Option<&Path>) -> DesktopAppsSnapshot {
        DesktopAppsSnapshot {
            running: collect_running_apps(),
            installed: collect_installed_apps_cached(home_dir),
            ..Default::default()
        }
    }

    pub fn collect_snapshot(home_dir: Option<&Path>) -> DesktopAppsSnapshot {
        // SAFETY: Both calls are strictly read-only TCC preflight checks and NEVER prompt.
        let screen_recording_granted = unsafe { CGPreflightScreenCaptureAccess() };
        let accessibility_granted = unsafe { AXIsProcessTrusted() };

        let windows_by_pid = if screen_recording_granted {
            collect_visible_windows_when_permitted()
        } else {
            HashMap::new()
        };

        DesktopAppsSnapshot {
            windows_by_pid,
            screen_recording_granted,
            accessibility_granted,
            ..inventory(home_dir)
        }
    }
}
