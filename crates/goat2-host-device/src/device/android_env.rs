use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AndroidSdkInfo {
    pub root: PathBuf,
    pub adb: PathBuf,
    pub emulator: Option<PathBuf>,
    pub avdmanager: Option<PathBuf>,
    pub(crate) has_sdk_root: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AndroidTool {
    Adb,
    Emulator,
    AvdManager,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AndroidDiscoveryContext {
    pub platform: &'static str,
    pub system_prefixes: Vec<PathBuf>,
    pub system_sdk_roots: Vec<PathBuf>,
}

impl AndroidDiscoveryContext {
    pub(crate) fn for_platform(platform: &'static str) -> Self {
        match platform {
            "macos" => Self {
                platform,
                system_prefixes: vec![PathBuf::from("/opt/homebrew"), PathBuf::from("/usr/local")],
                system_sdk_roots: Vec::new(),
            },
            "linux" => Self {
                platform,
                system_prefixes: vec![
                    PathBuf::from("/home/linuxbrew/.linuxbrew"),
                    PathBuf::from("/usr/local"),
                ],
                system_sdk_roots: vec![
                    PathBuf::from("/opt/android-sdk"),
                    PathBuf::from("/usr/lib/android-sdk"),
                ],
            },
            _ => Self {
                platform,
                system_prefixes: Vec::new(),
                system_sdk_roots: Vec::new(),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AndroidSdkDiscovery {
    pub sdk: Option<AndroidSdkInfo>,
    pub env_hints: Vec<(&'static str, Option<PathBuf>)>,
    pub adb_tried: Vec<PathBuf>,
    pub emulator_tried: Vec<PathBuf>,
    pub avdmanager_tried: Vec<PathBuf>,
    pub path_dir_count: usize,
    pub platform: &'static str,
}

impl AndroidSdkDiscovery {
    pub fn missing_tool_message(&self, tool: AndroidTool) -> String {
        let windows = self.platform == "windows";
        let (tool_name, tried, guidance) = match tool {
            AndroidTool::Adb => (
                if windows { "adb.exe" } else { "adb" },
                &self.adb_tried,
                "Install Android SDK Platform-Tools (for example via Android Studio or Homebrew), or set ANDROID_HOME to your SDK directory in the environment the GOAT host starts with (for a goat2-host service, add ANDROID_HOME=/path/to/sdk to <data-dir>/service.env and restart the host).",
            ),
            AndroidTool::Emulator => (
                if windows { "emulator.exe" } else { "emulator" },
                &self.emulator_tried,
                "Install the Android Emulator package under your SDK directory, or set ANDROID_HOME to the SDK containing emulator (for a goat2-host service, add ANDROID_HOME=/path/to/sdk to <data-dir>/service.env and restart the host).",
            ),
            AndroidTool::AvdManager => (
                if windows {
                    "avdmanager.bat"
                } else {
                    "avdmanager"
                },
                &self.avdmanager_tried,
                "Install Android SDK Command-line Tools (cmdline-tools/latest or Homebrew android-commandlinetools), or set ANDROID_HOME to the SDK containing cmdline-tools (for a goat2-host service, add ANDROID_HOME=/path/to/sdk to <data-dir>/service.env and restart the host).",
            ),
        };
        let mut places: Vec<String> = self
            .env_hints
            .iter()
            .map(|(name, value)| match value {
                Some(path) => format!("{name}={}", path.display()),
                None => format!("{name} (unset)"),
            })
            .collect();
        const MAX_TRIED_SHOWN: usize = 16;
        for path in tried.iter().take(MAX_TRIED_SHOWN) {
            places.push(path.display().to_string());
        }
        if tried.len() > MAX_TRIED_SHOWN {
            places.push(format!("(+{} more)", tried.len() - MAX_TRIED_SHOWN));
        }
        places.push(match self.path_dir_count {
            0 => "PATH (unset or empty)".to_owned(),
            1 => "PATH (1 directory)".to_owned(),
            n => format!("PATH ({n} directories)"),
        });
        format!(
            "Android SDK tool `{tool_name}` was not found. Tried: {}. {guidance}",
            places.join(", ")
        )
    }
}

fn var(name: &str) -> Option<OsString> {
    std::env::var_os(name).filter(|v| !v.is_empty())
}

fn push_unique(list: &mut Vec<PathBuf>, path: PathBuf) {
    if !path.as_os_str().is_empty() && !list.contains(&path) {
        list.push(path);
    }
}

fn is_safe_exec_dir(dir: &Path, windows: bool) -> bool {
    if windows {
        dir.to_str().map_or(dir.is_absolute(), |s| {
            goat2_engine_api::path_env::windows_absolute(s)
                || (cfg!(not(windows)) && goat2_engine_api::path_env::is_safe_posix_exec_dir(dir))
        })
    } else {
        goat2_engine_api::path_env::is_safe_posix_exec_dir(dir)
    }
}

fn safe_path_dirs(raw: &std::ffi::OsStr, windows: bool) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if windows {
        if let Some(text) = raw.to_str() {
            for entry in goat2_engine_api::path_env::split_windows(text) {
                let dir = PathBuf::from(entry);
                if is_safe_exec_dir(&dir, true) {
                    push_unique(&mut out, dir);
                }
            }
            return out;
        }
    } else if let Some(text) = raw.to_str() {
        for dir in goat2_engine_api::path_env::posix_safe_executable_folders(text) {
            push_unique(&mut out, dir);
        }
        return out;
    }
    for dir in goat2_engine_api::path_env::split_paths(raw) {
        if is_safe_exec_dir(&dir, windows) {
            push_unique(&mut out, dir);
        }
    }
    out
}

fn raw_path_dirs(raw: &std::ffi::OsStr, windows: bool) -> Vec<PathBuf> {
    if windows {
        if let Some(text) = raw.to_str() {
            return goat2_engine_api::path_env::split_windows(text)
                .into_iter()
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .collect();
        }
    } else if let Some(text) = raw.to_str() {
        return text
            .split(':')
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .collect();
    }
    goat2_engine_api::path_env::split_paths(raw)
        .filter(|p| !p.as_os_str().is_empty())
        .collect()
}

fn join_paths_for_platform(dirs: &[PathBuf], windows: bool) -> Option<OsString> {
    if windows == cfg!(windows) {
        return std::env::join_paths(dirs).ok();
    }
    let sep = if windows { ";" } else { ":" };
    let mut joined = OsString::new();
    for (idx, dir) in dirs.iter().enumerate() {
        if idx > 0 {
            joined.push(sep);
        }
        joined.push(dir.as_os_str());
    }
    Some(joined)
}

fn infer_sdk_root_from_path(tool_path: &Path, tool: AndroidTool) -> Option<PathBuf> {
    let parent = tool_path.parent()?;
    let parent_name = parent.file_name()?.to_str()?;
    match tool {
        AndroidTool::Adb => parent_name
            .eq_ignore_ascii_case("platform-tools")
            .then(|| parent.parent().map(Path::to_path_buf))
            .flatten(),
        AndroidTool::Emulator => parent_name
            .eq_ignore_ascii_case("emulator")
            .then(|| parent.parent().map(Path::to_path_buf))
            .flatten(),
        AndroidTool::AvdManager => {
            if !parent_name.eq_ignore_ascii_case("bin") {
                return None;
            }
            let gp = parent.parent()?;
            let gp_name = gp.file_name()?.to_str()?;
            if gp_name.eq_ignore_ascii_case("tools") {
                return gp.parent().map(Path::to_path_buf);
            }
            let ggp = gp.parent()?;
            let ggp_name = ggp.file_name()?.to_str()?;
            ggp_name
                .eq_ignore_ascii_case("cmdline-tools")
                .then(|| ggp.parent().map(Path::to_path_buf))
                .flatten()
        }
    }
}

fn infer_sdk_root(tool_path: &Path, tool: AndroidTool) -> Option<PathBuf> {
    infer_sdk_root_from_path(tool_path, tool).or_else(|| {
        std::fs::canonicalize(tool_path)
            .ok()
            .and_then(|resolved| infer_sdk_root_from_path(&resolved, tool))
    })
}

fn compare_version_dir_names(a: &str, b: &str) -> std::cmp::Ordering {
    #[derive(PartialEq, Eq)]
    enum Seg<'a> {
        Num(u64),
        Text(&'a str),
    }
    fn parse(s: &str) -> Vec<Seg<'_>> {
        s.split(['.', '-', '_'])
            .filter(|seg| !seg.is_empty())
            .map(|seg| match seg.parse::<u64>() {
                Ok(n) => Seg::Num(n),
                Err(_) => Seg::Text(seg),
            })
            .collect()
    }
    let pa = parse(a);
    let pb = parse(b);
    let len = pa.len().max(pb.len());
    for i in 0..len {
        let ord = match (pa.get(i), pb.get(i)) {
            (Some(Seg::Num(x)), Some(Seg::Num(y))) => x.cmp(y),
            (Some(Seg::Num(_)), Some(Seg::Text(_))) => std::cmp::Ordering::Greater,
            (Some(Seg::Text(_)), Some(Seg::Num(_))) => std::cmp::Ordering::Less,
            (Some(Seg::Text(x)), Some(Seg::Text(y))) => x.cmp(y),
            // A trailing numeric segment (e.g. 19.0.1 vs 19.0) is newer; a trailing text suffix (19.0-rc1 vs 19.0) is older.
            (Some(Seg::Num(x)), None) => x.cmp(&0),
            (None, Some(Seg::Num(y))) => 0u64.cmp(y),
            (Some(Seg::Text(_)), None) => std::cmp::Ordering::Less,
            (None, Some(Seg::Text(_))) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        };
        if ord != std::cmp::Ordering::Equal {
            return ord;
        }
    }
    a.cmp(b)
}

fn find_avdmanager_in_root(
    root: &Path,
    avdmanager_name: &str,
    tried: &mut Vec<PathBuf>,
) -> Option<PathBuf> {
    let latest = root.join("cmdline-tools/latest/bin").join(avdmanager_name);
    push_unique(tried, latest.clone());
    if latest.is_file() {
        return Some(latest);
    }
    let cmdline_dir = root.join("cmdline-tools");
    if let Ok(entries) = std::fs::read_dir(&cmdline_dir) {
        let mut version_dirs: Vec<(String, PathBuf)> = entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_str()?.to_owned();
                if name == "latest" || name.starts_with('.') {
                    return None;
                }
                let path = entry.path();
                path.is_dir().then_some((name, path))
            })
            .collect();
        version_dirs.sort_by(|(a, _), (b, _)| compare_version_dir_names(b, a));
        for (_, dir) in version_dirs {
            let cand = dir.join("bin").join(avdmanager_name);
            push_unique(tried, cand.clone());
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    let legacy = root.join("tools/bin").join(avdmanager_name);
    push_unique(tried, legacy.clone());
    legacy.is_file().then_some(legacy)
}

fn homebrew_prefixes_for(
    get: &impl Fn(&str) -> Option<OsString>,
    ctx: &AndroidDiscoveryContext,
    windows: bool,
) -> Vec<PathBuf> {
    let mut prefixes = Vec::new();
    if let Some(raw) = get("HOMEBREW_PREFIX") {
        let prefix = PathBuf::from(raw);
        if is_safe_exec_dir(&prefix, windows) {
            push_unique(&mut prefixes, prefix);
        }
    }
    for prefix in &ctx.system_prefixes {
        push_unique(&mut prefixes, prefix.clone());
    }
    prefixes
}

pub(crate) fn discover_android_sdk_with(
    get: &impl Fn(&str) -> Option<OsString>,
    ctx: &AndroidDiscoveryContext,
) -> AndroidSdkDiscovery {
    let windows = ctx.platform == "windows";
    let adb_name = if windows { "adb.exe" } else { "adb" };
    let emulator_name = if windows { "emulator.exe" } else { "emulator" };
    let avdmanager_name = if windows {
        "avdmanager.bat"
    } else {
        "avdmanager"
    };

    let android_home = get("ANDROID_HOME").map(PathBuf::from);
    let android_sdk_root = get("ANDROID_SDK_ROOT").map(PathBuf::from);
    let env_hints = vec![
        ("ANDROID_HOME", android_home.clone()),
        ("ANDROID_SDK_ROOT", android_sdk_root.clone()),
    ];
    let home = get("HOME")
        .or_else(|| get("USERPROFILE"))
        .map(PathBuf::from);
    let homebrew_prefixes = homebrew_prefixes_for(get, ctx, windows);

    let path_env = get("PATH").or_else(|| windows.then(|| get("Path")).flatten());
    let path_dirs = path_env
        .as_deref()
        .map(|raw| safe_path_dirs(raw, windows))
        .unwrap_or_default();
    let path_dir_count = path_dirs.len();

    let mut extra_bin_dirs = Vec::new();
    for prefix in &homebrew_prefixes {
        push_unique(&mut extra_bin_dirs, prefix.join("bin"));
    }
    if ctx.platform == "linux"
        && let Some(h) = &home
        && is_safe_exec_dir(h, false)
    {
        push_unique(&mut extra_bin_dirs, h.join(".local/bin"));
    }

    let mut tool_bin_dirs = path_dirs;
    for dir in &extra_bin_dirs {
        push_unique(&mut tool_bin_dirs, dir.clone());
    }

    let mut candidate_roots = Vec::new();
    if let Some(ref root) = android_home {
        push_unique(&mut candidate_roots, root.clone());
    }
    if let Some(ref root) = android_sdk_root {
        push_unique(&mut candidate_roots, root.clone());
    }
    match ctx.platform {
        "macos" => {
            if let Some(h) = &home {
                push_unique(&mut candidate_roots, h.join("Library/Android/sdk"));
                push_unique(&mut candidate_roots, h.join("Android/Sdk"));
                push_unique(&mut candidate_roots, h.join("Android/sdk"));
            }
        }
        "linux" => {
            if let Some(h) = &home {
                push_unique(&mut candidate_roots, h.join("Android/Sdk"));
                push_unique(&mut candidate_roots, h.join("Android/sdk"));
            }
        }
        "windows" => {
            if let Some(h) = get("LOCALAPPDATA")
                .map(PathBuf::from)
                .or_else(|| get("USERPROFILE").map(|u| PathBuf::from(u).join("AppData/Local")))
            {
                push_unique(&mut candidate_roots, h.join("Android/Sdk"));
            }
            for key in ["ProgramFiles", "ProgramFiles(x86)"] {
                if let Some(pf) = get(key) {
                    push_unique(
                        &mut candidate_roots,
                        PathBuf::from(pf).join("Android/android-sdk"),
                    );
                }
            }
        }
        _ => {}
    }
    for sys_root in &ctx.system_sdk_roots {
        push_unique(&mut candidate_roots, sys_root.clone());
    }
    for prefix in &homebrew_prefixes {
        push_unique(
            &mut candidate_roots,
            prefix.join("share/android-commandlinetools"),
        );
        push_unique(&mut candidate_roots, prefix.join("share/android-sdk"));
    }

    // Derive additional candidate SDK roots from any adb, emulator, or avdmanager on PATH / Homebrew.
    for dir in &tool_bin_dirs {
        for (name, tool) in [
            (adb_name, AndroidTool::Adb),
            (emulator_name, AndroidTool::Emulator),
            (avdmanager_name, AndroidTool::AvdManager),
        ] {
            let cand = dir.join(name);
            if cand.is_file()
                && let Some(root) = infer_sdk_root(&cand, tool)
            {
                push_unique(&mut candidate_roots, root);
            }
        }
    }

    // 1. Resolve adb.
    let mut adb_tried = Vec::new();
    let mut adb_found: Option<(PathBuf, Option<PathBuf>)> = None;
    for root in &candidate_roots {
        let cand = root.join("platform-tools").join(adb_name);
        push_unique(&mut adb_tried, cand.clone());
        if adb_found.is_none() && cand.is_file() {
            adb_found = Some((cand, Some(root.clone())));
        }
    }
    for dir in &extra_bin_dirs {
        push_unique(&mut adb_tried, dir.join(adb_name));
    }
    if adb_found.is_none() {
        for dir in &tool_bin_dirs {
            let cand = dir.join(adb_name);
            if cand.is_file() {
                let inferred = infer_sdk_root(&cand, AndroidTool::Adb);
                adb_found = Some((cand, inferred));
                break;
            }
        }
    }

    // 2. Resolve emulator (preferring adb's SDK root first when present).
    let mut ordered_roots = Vec::new();
    if let Some((_, Some(ref adb_root))) = adb_found {
        push_unique(&mut ordered_roots, adb_root.clone());
    }
    for root in &candidate_roots {
        push_unique(&mut ordered_roots, root.clone());
    }

    let mut emulator_tried = Vec::new();
    let mut emulator_found: Option<(PathBuf, Option<PathBuf>)> = None;
    for root in &ordered_roots {
        let cand = root.join("emulator").join(emulator_name);
        push_unique(&mut emulator_tried, cand.clone());
        if emulator_found.is_none() && cand.is_file() {
            emulator_found = Some((cand, Some(root.clone())));
        }
    }
    for dir in &extra_bin_dirs {
        push_unique(&mut emulator_tried, dir.join(emulator_name));
    }
    if emulator_found.is_none() {
        for dir in &tool_bin_dirs {
            let cand = dir.join(emulator_name);
            if cand.is_file() {
                let inferred = infer_sdk_root(&cand, AndroidTool::Emulator);
                emulator_found = Some((cand, inferred));
                break;
            }
        }
    }

    // 3. Resolve avdmanager (cmdline-tools/latest, versioned cmdline-tools/*, tools/bin, PATH, Homebrew).
    let mut avdmanager_tried = Vec::new();
    let mut avdmanager_found: Option<(PathBuf, Option<PathBuf>)> = None;
    for root in &ordered_roots {
        if let Some(found) = find_avdmanager_in_root(root, avdmanager_name, &mut avdmanager_tried)
            && avdmanager_found.is_none()
        {
            avdmanager_found = Some((found, Some(root.clone())));
        }
    }
    for dir in &extra_bin_dirs {
        push_unique(&mut avdmanager_tried, dir.join(avdmanager_name));
    }
    if avdmanager_found.is_none() {
        for dir in &tool_bin_dirs {
            let cand = dir.join(avdmanager_name);
            if cand.is_file() {
                let inferred = infer_sdk_root(&cand, AndroidTool::AvdManager);
                avdmanager_found = Some((cand, inferred));
                break;
            }
        }
    }

    let sdk = adb_found.map(|(adb, adb_root)| {
        let emu_root = emulator_found.as_ref().and_then(|(_, r)| r.clone());
        let avd_root = avdmanager_found.as_ref().and_then(|(_, r)| r.clone());
        let is_env_root =
            |r: &PathBuf| android_home.as_ref() == Some(r) || android_sdk_root.as_ref() == Some(r);
        let (root, has_sdk_root) = match (adb_root, emu_root, avd_root) {
            (Some(ar), emu, avd)
                if is_env_root(&ar) || emu.as_ref() == Some(&ar) || avd.as_ref() == Some(&ar) =>
            {
                (ar, true)
            }
            (_, Some(er), _) => (er, true),
            (Some(ar), None, _) => (ar, true),
            (None, None, Some(avr)) => (avr, true),
            (None, None, None) => (
                adb.parent().unwrap_or_else(|| Path::new("")).to_path_buf(),
                false,
            ),
        };
        AndroidSdkInfo {
            root,
            adb,
            emulator: emulator_found.map(|(p, _)| p),
            avdmanager: avdmanager_found.map(|(p, _)| p),
            has_sdk_root,
        }
    });

    AndroidSdkDiscovery {
        sdk,
        env_hints,
        adb_tried,
        emulator_tried,
        avdmanager_tried,
        path_dir_count,
        platform: ctx.platform,
    }
}

#[cfg(test)]
fn find_android_sdk_with(
    get: &impl Fn(&str) -> Option<OsString>,
    platform: &'static str,
) -> Option<AndroidSdkInfo> {
    discover_android_sdk_with(get, &AndroidDiscoveryContext::for_platform(platform)).sdk
}

pub fn discover_android_sdk() -> AndroidSdkDiscovery {
    discover_android_sdk_with(
        &var,
        &AndroidDiscoveryContext::for_platform(std::env::consts::OS),
    )
}

pub fn find_android_sdk() -> Option<AndroidSdkInfo> {
    discover_android_sdk().sdk
}

pub fn android_avds_available() -> bool {
    find_android_sdk().is_some_and(|s| s.emulator.is_some())
}

fn find_android_java_home_with(
    get: &impl Fn(&str) -> Option<OsString>,
    platform: &str,
) -> Option<PathBuf> {
    let windows = platform == "windows";
    let mut candidates: Vec<PathBuf> = get("JAVA_HOME").into_iter().map(PathBuf::from).collect();
    let home = get("HOME")
        .or_else(|| get("USERPROFILE"))
        .map(PathBuf::from);
    match platform {
        "macos" => {
            candidates.push(PathBuf::from(
                "/Applications/Android Studio.app/Contents/jbr/Contents/Home",
            ));
            if let Some(h) = home {
                candidates
                    .push(h.join("Applications/Android Studio.app/Contents/jbr/Contents/Home"));
            }
            if let Some(brew) = get("HOMEBREW_PREFIX").map(PathBuf::from)
                && is_safe_exec_dir(&brew, false)
            {
                candidates.push(brew.join("opt/openjdk/libexec/openjdk.jdk/Contents/Home"));
            }
            candidates.push(PathBuf::from(
                "/opt/homebrew/opt/openjdk/libexec/openjdk.jdk/Contents/Home",
            ));
            candidates.push(PathBuf::from(
                "/usr/local/opt/openjdk/libexec/openjdk.jdk/Contents/Home",
            ));
        }
        "linux" => {
            candidates.extend([
                PathBuf::from("/opt/android-studio/jbr"),
                PathBuf::from("/usr/local/android-studio/jbr"),
            ]);
            if let Some(h) = home {
                candidates.push(h.join("android-studio/jbr"));
            }
        }
        "windows" => {
            if let Some(h) = get("ProgramFiles") {
                candidates.push(PathBuf::from(h).join("Android/Android Studio/jbr"));
            }
            if let Some(h) = get("LOCALAPPDATA") {
                candidates.push(PathBuf::from(h).join("Programs/Android Studio/jbr"));
            }
        }
        _ => {}
    }
    candidates.into_iter().find(|p| {
        p.join("bin")
            .join(if windows { "java.exe" } else { "java" })
            .is_file()
    })
}
pub fn find_android_java_home() -> Option<PathBuf> {
    find_android_java_home_with(&var, std::env::consts::OS)
}

pub(crate) fn device_host_env_overrides_with(
    get: &impl Fn(&str) -> Option<OsString>,
    ctx: &AndroidDiscoveryContext,
) -> Vec<(OsString, OsString)> {
    let windows = ctx.platform == "windows";
    let mut out = vec![
        ("FORCE_COLOR".into(), "0".into()),
        ("NO_COLOR".into(), "1".into()),
    ];
    if let Some(sdk) = discover_android_sdk_with(get, ctx).sdk {
        if sdk.has_sdk_root {
            out.push(("ANDROID_HOME".into(), sdk.root.as_os_str().to_owned()));
            if get("ANDROID_SDK_ROOT").is_none() {
                out.push(("ANDROID_SDK_ROOT".into(), sdk.root.as_os_str().to_owned()));
            }
        }
        let (key, path) = if let Some(p) = get("PATH") {
            ("PATH", p)
        } else if windows && let Some(p) = get("Path") {
            ("Path", p)
        } else {
            ("PATH", OsString::new())
        };
        let mut dirs = Vec::new();
        if let Some(parent) = sdk.adb.parent() {
            push_unique(&mut dirs, parent.to_path_buf());
        }
        if let Some(parent) = sdk.emulator.as_deref().and_then(Path::parent) {
            push_unique(&mut dirs, parent.to_path_buf());
        }
        if let Some(parent) = sdk.avdmanager.as_deref().and_then(Path::parent) {
            push_unique(&mut dirs, parent.to_path_buf());
        }
        for dir in raw_path_dirs(&path, windows) {
            push_unique(&mut dirs, dir);
        }
        if let Some(path) = join_paths_for_platform(&dirs, windows) {
            out.push((key.into(), path));
        }
    }
    if let Some(java) = find_android_java_home_with(get, ctx.platform)
        && get("JAVA_HOME").as_deref() != Some(java.as_os_str())
    {
        out.push(("JAVA_HOME".into(), java.into_os_string()));
    }
    out
}

pub fn device_host_env_overrides_os() -> Vec<(OsString, OsString)> {
    device_host_env_overrides_with(
        &var,
        &AndroidDiscoveryContext::for_platform(std::env::consts::OS),
    )
}

pub fn parse_emulator_version(output: &str) -> Option<(u32, u32, u32)> {
    let rest = output.split("Android emulator version ").nth(1)?;
    let mut parts = rest
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .next()?
        .split('.');
    Some((
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ))
}
pub fn software_gpu_flag_for_emulator_version(version: Option<(u32, u32, u32)>) -> &'static str {
    if version.is_none_or(|v| v >= (36, 4, 9)) {
        "-gpu software"
    } else {
        "-gpu swiftshader_indirect"
    }
}
/// Most guest cores GOAT gives an emulator it starts. QEMU runs one host thread per guest core, so
/// an AVD set to 8 cores kept 8 host cores busy (803% CPU) while it sat idle.
pub const MAX_EMULATOR_CORES: usize = 4;

/// Builds `EXPO_DEVICE_HUB_EMULATOR_EXTRA_ARGS`: the operator's own arguments first, then a GPU
/// default, camera overrides, `-no-audio` (QEMU's audio backend polls a host thread even while the
/// guest is silent), a `-cores` cap (`MAX_EMULATOR_CORES`, never above `host_cores`) and
/// `-no-snapshot-save`. A `-gpu`, `-audio`/`-no-audio` or `-cores` the operator already set is
/// kept as written.
pub fn build_emulator_extra_args(
    existing: Option<&str>,
    is_macos_or_windows: bool,
    linux_headless_no_gpu: bool,
    version: Option<(u32, u32, u32)>,
    camera_overrides: &[&str],
    host_cores: Option<usize>,
) -> String {
    let mut tokens = Vec::new();
    let mut input = quoted_tokens(existing.unwrap_or_default())
        .into_iter()
        .peekable();
    while let Some(token) = input.next() {
        if token == "-snapshot" {
            if input.peek().is_some_and(|v| !v.starts_with('-')) {
                input.next();
            }
            continue;
        }
        if matches!(token, "-no-snapshot" | "-no-snapshot-save") {
            continue;
        }
        tokens.push(token.to_owned());
    }
    let cores_set = tokens.iter().any(|v| unquoted(v) == "-cores");
    if !tokens.iter().any(|v| v == "-gpu") {
        if is_macos_or_windows {
            tokens.extend(["-gpu".into(), "host".into()]);
        } else if linux_headless_no_gpu {
            tokens.extend(
                software_gpu_flag_for_emulator_version(version)
                    .split_whitespace()
                    .map(str::to_owned),
            );
        }
    }
    for override_arg in camera_overrides {
        let mut parts = quoted_tokens(override_arg).into_iter();
        if let Some(flag) = parts.next()
            && !tokens.iter().any(|v| v == flag)
        {
            tokens.push(flag.to_owned());
            tokens.extend(parts.map(str::to_owned));
        }
    }
    if !tokens
        .iter()
        .any(|v| matches!(unquoted(v).as_str(), "-audio" | "-no-audio"))
    {
        tokens.push("-no-audio".into());
    }
    if !cores_set {
        let cores = host_cores
            .unwrap_or(MAX_EMULATOR_CORES)
            .clamp(1, MAX_EMULATOR_CORES);
        tokens.extend(["-cores".to_owned(), cores.to_string()]);
    }
    tokens.push("-no-snapshot-save".into());
    tokens.join(" ")
}

/// A token as the downstream shell-style parser reads it: quotes removed, escapes resolved.
fn unquoted(token: &str) -> String {
    let mut out = String::with_capacity(token.len());
    let mut quote = None;
    let mut escaped = false;
    for c in token.chars() {
        if escaped {
            out.push(c);
            escaped = false;
        } else if c == '\\' && quote != Some('\'') {
            escaped = true;
        } else if let Some(q) = quote {
            if c == q {
                quote = None;
            } else {
                out.push(c);
            }
        } else if c == '\'' || c == '"' {
            quote = Some(c);
        } else {
            out.push(c);
        }
    }
    out
}

// Preserve the original spelling, including quotes and escapes, for the downstream parser.
fn quoted_tokens(input: &str) -> Vec<&str> {
    let mut result = Vec::new();
    let mut start = None;
    let mut quote = None;
    let mut escaped = false;
    for (i, c) in input.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' && quote != Some('\'') {
            escaped = true;
        } else if let Some(q) = quote {
            if c == q {
                quote = None;
            }
        } else if c == '\'' || c == '"' {
            quote = Some(c);
        } else if c.is_whitespace() {
            if let Some(begin) = start.take() {
                result.push(&input[begin..i]);
            }
            continue;
        }
        if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(begin) = start {
        result.push(&input[begin..]);
    }
    result
}

/// `EXPO_DEVICE_HUB_EMULATOR_EXTRA_ARGS` split into the argv the hub's shell-style parser gives the emulator.
pub(crate) fn split_emulator_args(args: &str) -> Vec<String> {
    quoted_tokens(args).into_iter().map(unquoted).collect()
}

/// adb's own default server address.
pub(crate) const DEFAULT_ADB_SERVER_ADDR: &str = "127.0.0.1:5037";

/// The adb server every adb client of GOAT talks to (#6553). The `adb` and `emulator` commands GOAT and the hub run
/// read `ADB_SERVER_SOCKET` and `ANDROID_ADB_SERVER_PORT` from the environment they inherit from the host; the
/// agent-iphone sidecar gets the same address from `goat2_phone::resolve_adb_server_addr`; GOAT's own socket reads
/// (the presence watcher, the adb server check) use this. A Windows host service gets the variable from the
/// person's User environment when it starts. A value adb would not use the way GOAT does (not a port, not a
/// loopback `tcp:` socket) is an error naming it, never a silent fall back to 5037.
pub(crate) fn adb_server_addr() -> Result<String, String> {
    adb_server_addr_from(|key| std::env::var_os(key))
}

pub(crate) fn adb_server_addr_from(
    get: impl Fn(&str) -> Option<OsString>,
) -> Result<String, String> {
    let text = |name: &str| {
        get(name)
            .map(|v| v.to_string_lossy().trim().to_owned())
            .filter(|v| !v.is_empty())
    };
    // adb reads ADB_SERVER_SOCKET before ANDROID_ADB_SERVER_PORT.
    if let Some(socket) = text("ADB_SERVER_SOCKET") {
        return loopback_tcp_socket(&socket).ok_or_else(|| {
            format!(
                "ADB_SERVER_SOCKET={socket} is not a loopback tcp:<host>:<port> address, so GOAT cannot use \
                 that adb server. Unset it or set it to tcp:localhost:<port>, then restart the GOAT host."
            )
        });
    }
    if let Some(port) = text("ANDROID_ADB_SERVER_PORT") {
        return parse_port(&port)
            .map(|port| format!("127.0.0.1:{port}"))
            .ok_or_else(|| {
                format!(
                    "ANDROID_ADB_SERVER_PORT={port} is not a port number between 1 and 65535. Fix it in the \
                     environment the GOAT host starts with, then restart the GOAT host."
                )
            });
    }
    Ok(DEFAULT_ADB_SERVER_ADDR.to_owned())
}

fn parse_port(text: &str) -> Option<u16> {
    text.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| text.parse::<u16>().ok())
        .flatten()
        .filter(|port| *port != 0)
}

/// `tcp:<host>:<port>` (`tcp::<port>`, `localhost`, a loopback IP) as a socket address; `None` for anything else.
fn loopback_tcp_socket(socket: &str) -> Option<String> {
    let rest = socket
        .strip_prefix("tcp:")
        .or_else(|| socket.strip_prefix("TCP:"))?;
    let (host, port) = rest.rsplit_once(':')?;
    let port = parse_port(port.trim())?;
    let host = host.trim();
    if host.is_empty() || host.eq_ignore_ascii_case("localhost") {
        return Some(format!("127.0.0.1:{port}"));
    }
    let bare = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    match bare.parse::<std::net::IpAddr>().ok()? {
        std::net::IpAddr::V4(ip) if ip.is_loopback() => Some(format!("{ip}:{port}")),
        std::net::IpAddr::V6(ip) if ip.is_loopback() => Some(format!("[{ip}]:{port}")),
        _ => None,
    }
}

#[cfg(test)]
#[path = "android_env_tests.rs"]
mod tests;
