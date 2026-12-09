use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct AndroidSdkInfo {
    pub root: PathBuf,
    pub adb: PathBuf,
    pub emulator: Option<PathBuf>,
    pub avdmanager: Option<PathBuf>,
}

fn var(name: &str) -> Option<OsString> {
    std::env::var_os(name).filter(|v| !v.is_empty())
}

fn sdk_at(root: PathBuf, windows: bool) -> Option<AndroidSdkInfo> {
    let adb = root
        .join("platform-tools")
        .join(if windows { "adb.exe" } else { "adb" });
    if !adb.is_file() {
        return None;
    }
    let emulator = root
        .join("emulator")
        .join(if windows { "emulator.exe" } else { "emulator" });
    let name = if windows {
        "avdmanager.bat"
    } else {
        "avdmanager"
    };
    let latest = root.join("cmdline-tools/latest/bin").join(name);
    let legacy = root.join("tools/bin").join(name);
    Some(AndroidSdkInfo {
        root,
        adb,
        emulator: emulator.is_file().then_some(emulator),
        avdmanager: if latest.is_file() {
            Some(latest)
        } else {
            legacy.is_file().then_some(legacy)
        },
    })
}

fn find_android_sdk_with(
    get: &impl Fn(&str) -> Option<OsString>,
    platform: &str,
) -> Option<AndroidSdkInfo> {
    let windows = platform == "windows";
    let home = get("HOME")
        .or_else(|| get("USERPROFILE"))
        .map(PathBuf::from);
    let mut candidates: Vec<PathBuf> = [get("ANDROID_HOME"), get("ANDROID_SDK_ROOT")]
        .into_iter()
        .flatten()
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .collect();
    match platform {
        "macos" => {
            if let Some(h) = &home {
                candidates.push(h.join("Library/Android/sdk"));
            }
        }
        "linux" => {
            if let Some(h) = &home {
                candidates.push(h.join("Android/Sdk"));
            }
        }
        "windows" => {
            if let Some(h) = get("LOCALAPPDATA")
                .map(PathBuf::from)
                .or_else(|| get("USERPROFILE").map(|h| PathBuf::from(h).join("AppData/Local")))
            {
                candidates.push(h.join("Android/Sdk"));
            }
        }
        _ => {}
    }
    for root in candidates {
        if let Some(sdk) = sdk_at(root, windows) {
            return Some(sdk);
        }
    }
    let path = get("PATH").or_else(|| get("Path"))?;
    for dir in goat2_engine_api::path_env::executable_folders(&path) {
        let adb = dir.join(if windows { "adb.exe" } else { "adb" });
        if adb.is_file() {
            let resolved = std::fs::canonicalize(&adb).unwrap_or(adb);
            if let Some(root) = resolved.parent().and_then(Path::parent)
                && let Some(sdk) = sdk_at(root.to_path_buf(), windows)
            {
                return Some(sdk);
            }
        }
    }
    None
}

pub fn find_android_sdk() -> Option<AndroidSdkInfo> {
    find_android_sdk_with(&var, std::env::consts::OS)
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

pub fn device_host_env_overrides_os() -> Vec<(OsString, OsString)> {
    let mut out = vec![
        ("FORCE_COLOR".into(), "0".into()),
        ("NO_COLOR".into(), "1".into()),
    ];
    if let Some(sdk) = find_android_sdk() {
        out.push(("ANDROID_HOME".into(), sdk.root.as_os_str().to_owned()));
        if var("ANDROID_SDK_ROOT").is_none() {
            out.push(("ANDROID_SDK_ROOT".into(), sdk.root.as_os_str().to_owned()));
        }
        let (key, path) = if let Some(p) = std::env::var_os("PATH") {
            ("PATH", p)
        } else if let Some(p) = std::env::var_os("Path") {
            ("Path", p)
        } else {
            ("PATH", OsString::new())
        };
        let mut dirs = vec![sdk.root.join("platform-tools")];
        if sdk.emulator.is_some() {
            dirs.push(sdk.root.join("emulator"));
        }
        for dir in goat2_engine_api::path_env::split_paths(&path) {
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
        if let Ok(path) = std::env::join_paths(dirs) {
            out.push((key.into(), path));
        }
    }
    if let Some(java) = find_android_java_home()
        && var("JAVA_HOME").as_deref() != Some(java.as_os_str())
    {
        out.push(("JAVA_HOME".into(), java.into_os_string()));
    }
    out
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn emulator_version_and_args() {
        assert_eq!(
            build_emulator_extra_args(
                Some("-snapshot 'my snapshot' -verbose -name 'hello world'"),
                false,
                false,
                None,
                &[],
                Some(16)
            ),
            "-verbose -name 'hello world' -no-audio -cores 4 -no-snapshot-save"
        );
        assert_eq!(
            parse_emulator_version("INFO | Android emulator version 36.4.9.0"),
            Some((36, 4, 9))
        );
        assert_eq!(
            software_gpu_flag_for_emulator_version(Some((36, 4, 8))),
            "-gpu swiftshader_indirect"
        );
        assert_eq!(
            software_gpu_flag_for_emulator_version(None),
            "-gpu software"
        );
        assert_eq!(
            build_emulator_extra_args(
                Some("-snapshot foo -verbose"),
                true,
                false,
                None,
                &[],
                Some(16)
            ),
            "-verbose -gpu host -no-audio -cores 4 -no-snapshot-save"
        );
    }
    /// QEMU runs one host thread per guest core; an AVD with `hw.cpu.ncore=8` measured 803% CPU.
    #[test]
    fn emulator_args_cap_cores_at_four_and_at_host_cores_unless_operator_set_them() {
        let args =
            |existing, cores| build_emulator_extra_args(existing, true, false, None, &[], cores);
        assert_eq!(
            args(None, Some(16)),
            "-gpu host -no-audio -cores 4 -no-snapshot-save"
        );
        assert_eq!(
            args(None, Some(2)),
            "-gpu host -no-audio -cores 2 -no-snapshot-save"
        );
        assert_eq!(
            args(None, Some(0)),
            "-gpu host -no-audio -cores 1 -no-snapshot-save"
        );
        assert_eq!(
            args(None, None),
            "-gpu host -no-audio -cores 4 -no-snapshot-save"
        );
        // The operator's own value wins, even above the cap and however it is quoted.
        assert_eq!(
            args(Some("-cores 8 -gpu swangle"), Some(16)),
            "-cores 8 -gpu swangle -no-audio -no-snapshot-save"
        );
        assert_eq!(
            args(Some("\"-cores\" 6"), Some(16)),
            "\"-cores\" 6 -gpu host -no-audio -no-snapshot-save"
        );
        assert_eq!(
            args(Some("'-cores' 6"), Some(16)),
            "'-cores' 6 -gpu host -no-audio -no-snapshot-save"
        );
        assert_eq!(
            args(Some("\\-cores 6"), Some(16)),
            "\\-cores 6 -gpu host -no-audio -no-snapshot-save"
        );
    }
    /// QEMU's audio backend keeps a host thread polling even while the guest is silent.
    #[test]
    fn emulator_args_disable_audio_unless_operator_chose_an_audio_backend() {
        let args = |existing| build_emulator_extra_args(existing, false, false, None, &[], Some(4));
        assert_eq!(args(None), "-no-audio -cores 4 -no-snapshot-save");
        assert_eq!(
            args(Some("-no-audio")),
            "-no-audio -cores 4 -no-snapshot-save"
        );
        assert_eq!(
            args(Some("-audio pa")),
            "-audio pa -cores 4 -no-snapshot-save"
        );
        assert_eq!(
            args(Some("'-audio' none")),
            "'-audio' none -cores 4 -no-snapshot-save"
        );
    }
    #[test]
    fn discovery_skips_invalid_hints_and_supports_physical_only() {
        let tmp = tempfile::tempdir().unwrap();
        let sdk = tmp.path().join("Android/Sdk");
        std::fs::create_dir_all(sdk.join("platform-tools")).unwrap();
        std::fs::write(sdk.join("platform-tools/adb"), "").unwrap();
        let get = |key: &str| match key {
            "HOME" => Some(tmp.path().as_os_str().to_owned()),
            "ANDROID_HOME" => Some("/missing".into()),
            _ => None,
        };
        let found = find_android_sdk_with(&get, "linux").unwrap();
        assert_eq!(found.root, sdk);
        assert!(found.emulator.is_none() && found.avdmanager.is_none());
    }
    #[test]
    fn existing_java_and_gpu_camera_rules() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("bin")).unwrap();
        std::fs::write(tmp.path().join("bin/java"), "").unwrap();
        let get = |key: &str| (key == "JAVA_HOME").then(|| tmp.path().as_os_str().to_owned());
        assert_eq!(
            find_android_java_home_with(&get, "linux"),
            Some(tmp.path().to_path_buf())
        );
        assert_eq!(
            software_gpu_flag_for_emulator_version(Some((36, 4, 9))),
            "-gpu software"
        );
        assert_eq!(
            software_gpu_flag_for_emulator_version(Some((37, 0, 0))),
            "-gpu software"
        );
        assert_eq!(
            build_emulator_extra_args(
                Some("-gpu guest -camera-front webcam0"),
                false,
                true,
                None,
                &["-camera-front emulated", "-camera-back emulated"],
                Some(4)
            ),
            "-gpu guest -camera-front webcam0 -camera-back emulated -no-audio -cores 4 -no-snapshot-save"
        );
    }
}
